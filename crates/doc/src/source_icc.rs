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
/// [`crate::cmyk::MAX_ICC`] bytes) that the CMS reads and that is not sRGB ([`is_srgb`]). `None`
/// leaves the samples as they are.
pub fn source_profile(icc: Option<&[u8]>, color: bool) -> Option<IccProfile> {
    let (icc, profile) = read_profile(icc, color)?;
    (!is_srgb(icc, &profile, color)).then_some(profile)
}

fn read_profile(icc: Option<&[u8]>, color: bool) -> Option<(&[u8], IccProfile)> {
    let space = if color { *b"RGB " } else { *b"GRAY" };
    let icc = icc.filter(|icc| crate::cmyk::valid_icc(icc, space))?;
    Some((icc, IccProfile::from_bytes(None, icc).ok()?))
}

/// How image-derived artwork reads RGB or gray samples in the active document. A matching
/// working RGB profile keeps its own components. Other profiles use the same display conversion
/// as the renderer, and untagged or unusable profiles already contain display samples.
pub struct SampleProfile {
    working: bool,
    source: Option<IccProfile>,
}

impl SampleProfile {
    pub fn resolve(icc: Option<&[u8]>, color: bool) -> Self {
        let Some((icc, source)) = read_profile(icc, color) else { return Self { working: false, source: None } };
        let working = color && vectorcraft_color::cms::active().uses_rgb_icc(&source);
        let source = (!working && !is_srgb(icc, &source, color)).then_some(source);
        Self { working, source }
    }

    pub fn uses_working_rgb(&self) -> bool {
        self.working
    }

    /// Whether the source has a nonmatching profile that needs display conversion.
    pub fn needs_conversion(&self) -> bool {
        self.source.is_some()
    }

    /// Convert a bounded run in place, keeping its alpha. If no transform is available, the
    /// pixels stay as they were, as in the renderer.
    pub fn convert_rgba(&self, rgba: &mut [[u8; 4]], scratch: &mut Scratch) {
        if let Some(source) = &self.source {
            let _ = rgba_in_srgb(rgba, source, source.kind == vectorcraft_color::cms::ProfileKind::Gray, scratch);
        }
    }

    /// Convert RGB pixels in place to the active document's RGB space, from the profile they are in
    /// and not through sRGB, so that colors outside sRGB keep their place. Pixels that are in that
    /// space already stay as they are. Pixels without a usable profile, and those that can't be
    /// converted from theirs, are taken as sRGB, as the renderer shows them.
    pub fn convert_to_working_rgb(&self, rgb: &mut [[u8; 3]]) {
        let cms = vectorcraft_color::cms::active();
        if self.working || (self.source.is_none() && cms.rgb_is_srgb()) {
            return;
        }
        let (mut src, mut dst) = (Vec::with_capacity(RUN * 3), vec![0.0; RUN * 3]);
        let mut convert = |source: Option<&IccProfile>, rgb: &mut [[u8; 3]]| {
            for run in rgb.chunks_mut(RUN) {
                src.clear();
                src.extend(run.as_flattened().iter().map(|v| f32::from(*v) / 255.0));
                let dst = dst.get_mut(..src.len())?;
                // A failed conversion fails on its first run, before any sample changed.
                cms.rgb_pixels_to_rgb(source, &src, dst)?;
                run.as_flattened_mut().iter_mut().zip(dst).for_each(|(v, x)| *v = (*x * 255.0).round() as u8);
            }
            Some(())
        };
        if self.source.as_ref().and_then(|source| convert(Some(source), rgb)).is_none() && !cms.rgb_is_srgb() {
            let _ = convert(None, rgb);
        }
    }
}

/// The largest change, as a fraction of a sample's full scale, that converting with an sRGB
/// profile may make: 16 steps of a 16-bit sample.
const SRGB_TOLERANCE: f32 = 16.0 / 65_535.0;

/// Whether gray (`color` false) or RGB profile `p`, read from `icc`, is sRGB. It must be a
/// tone-curve profile (with an RGB matrix), with no lookup-table tag (`A2B*` or `D2B*`), and
/// converting from it to sRGB must move no sample by more than [`SRGB_TOLERANCE`] over 1,024 gray
/// levels, and for RGB over 1,024 levels of each primary as well. A tone-curve profile converts
/// with its curves and matrix alone, and the ramps cover each curve with its matrix column. The
/// profile's data decides, not its name.
fn is_srgb(icc: &[u8], p: &IccProfile, color: bool) -> bool {
    const RAMP: u16 = 1024;
    let be = |at: usize| icc.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let tags = be(128).unwrap_or(0) as usize;
    let lut = (0..tags).any(|i| icc.get(132 + i * 12..135 + i * 12).is_some_and(|sig| sig == b"A2B" || sig == b"D2B"));
    if lut {
        return false;
    }
    let level = |i: u16| f32::from(i) / f32::from(RAMP - 1);
    let (n, src): (usize, Vec<f32>) = if color {
        // RUN pixels: the probe's buffers take RUN_BYTES, as a converted run's do.
        let ramps = (0..RAMP).flat_map(|i| {
            let v = level(i);
            [v, 0.0, 0.0, 0.0, v, 0.0, 0.0, 0.0, v, v, v, v]
        });
        (3, ramps.collect())
    } else {
        (1, (0..RAMP).map(level).collect())
    };
    let mut dst = vec![0.0; src.len() / n * 3];
    p.to_srgb_pixels(&src, &mut dst, Intent::RelativeColorimetric).is_some()
        && src
            .chunks_exact(n)
            .zip(dst.as_chunks::<3>().0)
            .all(|(s, d)| d.iter().enumerate().all(|(i, v)| (v - s.get(i).or(s.first()).copied().unwrap_or(0.0)).abs() <= SRGB_TOLERANCE))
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

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::cms;

    /// An sRGB profile is not converted from, and a wide-gamut RGB profile is.
    #[test]
    fn an_srgb_profile_leaves_the_samples_as_they_are() {
        let srgb = cms::icc_bytes(cms::SRGB).unwrap();
        assert!(source_profile(Some(&srgb), true).is_none(), "sRGB");
        let wide = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
        assert!(source_profile(Some(&wide), true).is_some(), "wide-gamut RGB");
    }

    /// A profile with a lookup-table tag is not taken as sRGB, though its curves match sRGB's.
    #[test]
    fn a_lookup_table_profile_is_not_taken_as_srgb() {
        let srgb = cms::icc_bytes(cms::SRGB).unwrap().to_vec();
        let p = IccProfile::from_bytes(None, &srgb).unwrap();
        assert!(is_srgb(&srgb, &p, true), "the tone-curve profile");
        for lut in [b"A2B0", b"A2B1", b"D2B0"] {
            let mut icc = srgb.clone();
            let desc = (0..u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize)
                .map(|i| 132 + i * 12)
                .find(|e| &icc[*e..*e + 4] == b"desc")
                .unwrap();
            icc[desc..desc + 4].copy_from_slice(lut);
            assert!(!is_srgb(&icc, &p, true), "with an {} tag", String::from_utf8_lossy(lut));
        }
    }

    /// Every 16-bit sample of an image tagged sRGB comes back unchanged.
    #[test]
    fn a_16_bit_srgb_image_keeps_every_sample() {
        let samples: Vec<u16> = (0..=u16::MAX).flat_map(|v| [v, v.wrapping_add(21_845), v.wrapping_add(43_690)]).collect();
        let img = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(256, 256, samples.clone()).unwrap();
        let srgb = cms::icc_bytes(cms::SRGB).unwrap();
        let out = in_srgb(DynamicImage::ImageRgb16(img), Some(&srgb));
        let out = out.as_rgb16().expect("still 16-bit RGB");
        assert!(out.as_raw() == &samples, "samples changed");
    }

    /// #13965: an image tagged with the file a built-in space exports as is in that working space,
    /// so its samples stay as they are. In another working space they convert to sRGB.
    #[test]
    fn an_image_in_the_builtin_working_space_keeps_its_samples() {
        for name in [cms::DISPLAY_P3, cms::PROPHOTO_RGB, cms::WIDE_GAMUT_RGB] {
            let icc = cms::icc_bytes(name).unwrap();
            let sampled = |working: &str| {
                let settings = cms::ColorSettings { rgb: working.into(), ..Default::default() };
                cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
                    let profile = SampleProfile::resolve(Some(&icc), true);
                    let mut px = [[200u8, 40, 90, 128]];
                    profile.convert_rgba(&mut px, &mut Scratch::default());
                    (profile.uses_working_rgb(), px)
                })
            };
            assert_eq!(sampled(name), (true, [[200, 40, 90, 128]]), "{name}");
            let (working, px) = sampled(cms::SRGB);
            assert!(!working && px != [[200, 40, 90, 128]], "{name}: {px:?}");
        }
    }

    /// Pixels converted to the document's RGB space show as they did: through that space's profile
    /// they give the sRGB color of their own profile, or their own numbers without a usable one.
    /// Those already in that space, sRGB included, keep their numbers.
    #[test]
    fn pixels_converted_to_the_working_space_show_the_same() {
        let icc = |name: &str| Some(cms::icc_bytes(name).unwrap().to_vec());
        let from = [[200u8, 60, 40], [90, 120, 100], [0, 0, 0], [255, 255, 255]];
        for (own, working, kept) in [
            (None, cms::DISPLAY_P3, false),
            (Some(vec![7; 200]), cms::DISPLAY_P3, false),
            (icc(cms::SRGB), cms::DISPLAY_P3, false),
            (icc(cms::WIDE_GAMUT_RGB), cms::DISPLAY_P3, false),
            (icc(cms::WIDE_GAMUT_RGB), cms::SRGB, false),
            (icc(cms::DISPLAY_P3), cms::DISPLAY_P3, true),
            (None, cms::SRGB, true),
            (icc(cms::SRGB), cms::SRGB, true),
        ] {
            cms::with_active(cms::for_document(Some(working), None), || {
                let profile = SampleProfile::resolve(own.as_deref(), true);
                // More pixels than one run.
                let mut px = from.repeat(RUN / 4 + 1);
                profile.convert_to_working_rgb(&mut px);
                assert_eq!(px[..4], px[RUN..], "{working}: the last run converts as the first");
                assert_eq!(px[..4] == from, kept, "{working}: {:?}", &px[..4]);
                let own = own.as_deref().and_then(|icc| IccProfile::from_bytes(None, icc).ok());
                for (px, from) in px.iter().zip(from) {
                    let unit = |px: [u8; 3]| px.map(|v| f32::from(v) / 255.0);
                    let shown = cms::active().rgb_to_srgb(unit(*px));
                    let want = own.as_ref().map_or(unit(from), |own| own.to_srgb(&unit(from), Intent::RelativeColorimetric).unwrap());
                    assert_eq!(
                        [0, 1, 2].map(|i| (shown[i] - want[i]).abs() < 0.02),
                        [true; 3],
                        "{working}: {from:?} as {px:?}, {shown:?} for {want:?}"
                    );
                }
            });
        }
    }
}
