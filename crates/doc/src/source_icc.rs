//! Gray and RGB image samples converted to sRGB from the ICC profile their file embeds: the
//! renderer draws them so, linked-image previews store them so, and the Eyedropper samples them so.
//! CMYK images are drawn from their inks, and an image without a usable gray or RGB profile keeps
//! its samples as they are.

use image::DynamicImage;
use vectorcraft_color::cms::{IccProfile, Intent};

/// The converter processes this many pixels at a time.
const RUN: usize = 4096;

/// The bytes [`convert`]'s buffers take: up to three values a pixel in, three out, as `f32`.
pub const RUN_BYTES: u64 = (RUN * 6 * 4) as u64;

/// The bytes converting the rows of an image `width` pixels wide, of gray (`color` false) or RGB
/// samples, from ICC profile `icc` takes besides the rows themselves: the color engine's copy of
/// the profile, a converted 16-bit RGBA row and [`RUN_BYTES`]. 0 without a profile of the samples'
/// color space ([`crate::cmyk::valid_icc`]), which leaves the rows as they are.
pub fn row_scratch(icc: Option<&[u8]>, color: bool, width: u32) -> u64 {
    let space = if color { *b"RGB " } else { *b"GRAY" };
    icc.filter(|icc| crate::cmyk::valid_icc(icc, space))
        .map_or(0, |icc| (icc.len() as u64).saturating_add(u64::from(width) * 8).saturating_add(RUN_BYTES))
}

/// The profile the gray (`color` false) or RGB samples of an image are converted from: `icc` when
/// it is a well-formed profile of their color space ([`crate::cmyk::valid_icc`], at most
/// [`crate::cmyk::MAX_ICC`] bytes) that the CMS reads. `None` leaves the samples as they
/// are.
pub fn source_profile(icc: Option<&[u8]>, color: bool) -> Option<IccProfile> {
    let space = if color { *b"RGB " } else { *b"GRAY" };
    let icc = icc.filter(|icc| crate::cmyk::valid_icc(icc, space))?;
    IccProfile::from_bytes(None, icc).ok()
}

/// `img` with its samples converted from ICC profile `icc` ([`source_profile`]) to sRGB, a gray
/// image staying gray. Alpha is left as it is. `img` comes back unchanged without a usable
/// profile, when the CMS can't convert from it, and for an image of another kind of samples.
pub fn in_srgb(mut img: DynamicImage, icc: Option<&[u8]>) -> DynamicImage {
    if let Some(profile) = source_profile(icc, img.color().has_color()) {
        convert_image(&mut img, &profile);
    }
    img
}

/// Converts an image in place using the same rules as [`in_srgb`].
pub(crate) fn convert_image(img: &mut DynamicImage, p: &IccProfile) {
    let (to8, to16) = (|v: f32| v.round() as u8, |v: f32| v.round() as u16);
    // A failed conversion fails on its first run, before any sample changed.
    let _converted = match img {
        DynamicImage::ImageLuma8(b) => convert(b, 1, 1, 1, p, 255.0, to8),
        DynamicImage::ImageLumaA8(b) => convert(b, 1, 2, 1, p, 255.0, to8),
        DynamicImage::ImageRgb8(b) => convert(b, 3, 3, 3, p, 255.0, to8),
        DynamicImage::ImageRgba8(b) => convert(b, 3, 4, 3, p, 255.0, to8),
        DynamicImage::ImageLuma16(b) => convert(b, 1, 1, 1, p, 65_535.0, to16),
        DynamicImage::ImageLumaA16(b) => convert(b, 1, 2, 1, p, 65_535.0, to16),
        DynamicImage::ImageRgb16(b) => convert(b, 3, 3, 3, p, 65_535.0, to16),
        DynamicImage::ImageRgba16(b) => convert(b, 3, 4, 3, p, 65_535.0, to16),
        DynamicImage::ImageRgb32F(b) => convert(b, 3, 3, 3, p, 1.0, |v| v),
        DynamicImage::ImageRgba32F(b) => convert(b, 3, 4, 3, p, 1.0, |v| v),
        _ => None,
    };
}

/// Straight (not premultiplied) RGBA pixels `rgba` with their colors converted from `p` to sRGB.
/// With `gray`, the pixels are gray (red, green and blue alike) and `p` is a gray profile: each
/// stays gray. `None`, with the pixels unchanged, when the CMS can't convert from `p`.
pub fn rgba_in_srgb(rgba: &mut [[u8; 4]], p: &IccProfile, gray: bool, scratch: &mut Scratch) -> Option<()> {
    let n = if gray { 1 } else { 3 };
    scratch.convert(rgba.as_flattened_mut(), [n, 4, 3], p, 255.0, |v| v.round() as u8)
}

/// [`rgba_in_srgb`] of 16-bit pixels.
pub fn rgba16_in_srgb(rgba: &mut [[u16; 4]], p: &IccProfile, gray: bool, scratch: &mut Scratch) -> Option<()> {
    let n = if gray { 1 } else { 3 };
    scratch.convert(rgba.as_flattened_mut(), [n, 4, 3], p, 65_535.0, |v| v.round() as u16)
}

/// Convert the first `n` samples (1: gray, 3: RGB) of each pixel of `samples`, `stride` samples a
/// pixel, from ICC profile `p` to sRGB with the relative colorimetric intent, a run of pixels at a
/// time. The sRGB values go into the first `out` samples of each pixel: a gray pixel takes the mean
/// of its sRGB values in each. `max` is a sample's largest value, and `back` turns a value of 0 to
/// `max` into a sample. `None` when the transform fails, which it does on the first run, before
/// any sample changed.
fn convert<T: Copy + Into<f32>>(
    samples: &mut [T],
    n: usize,
    stride: usize,
    out: usize,
    p: &IccProfile,
    max: f32,
    back: impl Fn(f32) -> T,
) -> Option<()> {
    Scratch::default().convert(samples, [n, stride, out], p, max, back)
}

/// The float buffers [`rgba_in_srgb`] and [`rgba16_in_srgb`] convert with, kept from one row of an
/// image to the next.
#[derive(Default)]
pub struct Scratch {
    src: Vec<f32>,
    dst: Vec<f32>,
}

impl Scratch {
    fn convert<T: Copy + Into<f32>>(
        &mut self,
        samples: &mut [T],
        [n, stride, out]: [usize; 3],
        p: &IccProfile,
        max: f32,
        back: impl Fn(f32) -> T,
    ) -> Option<()> {
        self.src.clear();
        self.src.reserve(RUN * n);
        self.dst.resize(RUN * 3, 0.0);
        for run in samples.chunks_mut(RUN * stride) {
            self.src.clear();
            self.src.extend(run.chunks_exact(stride).flat_map(|px| px.iter().take(n).map(|v| (*v).into() / max)));
            let rgb = self.dst.get_mut(..self.src.len() / n * 3)?;
            p.to_srgb_pixels(&self.src, rgb, Intent::RelativeColorimetric)?;
            for (px, rgb) in run.chunks_exact_mut(stride).zip(rgb.as_chunks::<3>().0) {
                let gray = rgb.iter().sum::<f32>() / 3.0;
                for (i, v) in px.iter_mut().take(out).enumerate() {
                    let c = if n == 1 { gray } else { rgb.get(i).copied().unwrap_or(gray) };
                    *v = back(c.clamp(0.0, 1.0) * max);
                }
            }
        }
        Some(())
    }
}
