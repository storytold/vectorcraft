//! AVIF images (`.avif`, the AV1 Image File Format) for File › Open and File › Place, decoded by
//! craft-image-codecs's `avif-decode` (craft-video's clean-room, pure-Rust AV1 decoder) when the
//! engine's `avif` feature is on (the default) and the build is native. The image is bounded
//! before decoding and converted to 8-bit sRGB RGBA for the common PNG storage path, as HEIC and
//! HEIF images are ([`super::heifread`]).
//!
//! The decoder reads the primary item as one `av01` picture or a `grid` of them, at 8, 10 or 12
//! bits, with an alpha auxiliary image, and applies the container's `clap`, `irot` and `imir`. The
//! tiles grids list are counted against the pixel allowance before they are decoded. A grid without
//! color information takes its first tile's ICC profile.
//! Colors become sRGB. The decoder gives a PQ or HLG image as linear light, which is clipped at SDR
//! reference white; an ICC profile beside it is not applied. In every other image an embedded RGB
//! ICC profile is converted by the color engine and wins over an `nclx` box. Without one that
//! converts, the `nclx` box's transfer curve is undone (the BT.709 one for codes 1, 6, 14 and 15, none for
//! linear samples, the sRGB one for the other codes), its Display P3 or BT.2020 primaries are
//! converted by their matrices, and other primaries are read as sRGB's. The EXIF resolution tags
//! size the image when both axes are in the range the other formats use
//! ([`vectorcraft_doc::ppi::in_range`]), their axes swapped when the container turns it an odd
//! number of quarter turns. An image sequence (animated AVIF) opens as its primary still image, the
//! first frame libavif writes; one without a still image, layered images and builds without the
//! decoder (the web build among them: a panic on wasm32 aborts instead of unwinding) refuse the
//! file with a message.

/// Brands that name an AVIF file: still images (`avif`) and image sequences (`avis`), AV1 Image
/// File Format v1.1.0 §8.
const BRANDS: [&[u8; 4]; 2] = [b"avif", b"avis"];

/// Whether this build has the AVIF decoder; without it [`decode`] refuses every file.
pub const DECODES: bool = cfg!(all(feature = "avif", not(target_arch = "wasm32")));

/// The message for a file that isn't a readable AVIF image.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
const UNREADABLE: &str = "the AVIF file can't be read";
/// The message for an image sequence, a layered image or another AV1 coding the decoder doesn't
/// read.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
const UNSUPPORTED: &str = "the AVIF file holds a kind of image that can't be read";

/// Recognize an AVIF file by its `ftyp` box: an AVIF brand ([`BRANDS`]) as the major brand or a
/// compatible one. [`super::heifread::is_heif`] refuses the same files, so the two never overlap.
pub fn is_avif(bytes: &[u8]) -> bool {
    let Some((b"ftyp", ftyp)) = super::jp2read::boxes(bytes).next() else { return false };
    let Some(major) = ftyp.get(..4).and_then(|b| <&[u8; 4]>::try_from(b).ok()) else { return false };
    if ftyp.len() < 8 {
        return false;
    }
    let compatible = ftyp.get(8..).unwrap_or_default().as_chunks::<4>().0;
    std::iter::once(major).chain(compatible).any(|brand| BRANDS.contains(&brand))
}

/// Without the decoder every AVIF file is refused.
#[cfg(not(all(feature = "avif", not(target_arch = "wasm32"))))]
pub(super) fn decode(_bytes: &[u8], _max_alloc: u64) -> Result<(image::RgbaImage, Option<(f64, f64)>), String> {
    Err("AVIF images can't be opened in this build".into())
}

/// The primary image as straight sRGB RGBA, decoded within `max_alloc` bytes, with the container's
/// crop, rotation and mirror applied, and the resolution its EXIF tags give the shown pixels. A
/// panic inside the decoder is reported as an unreadable file.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
pub(super) fn decode(bytes: &[u8], max_alloc: u64) -> Result<(image::RgbaImage, Option<(f64, f64)>), String> {
    vectorcraft_engine_base::guard::catch_panic(|| decoder::decode(bytes, max_alloc)).unwrap_or_else(|_| Err(UNREADABLE.into()))
}

/// Whether the container's `irot` properties of the primary item add up to an odd number of
/// quarter turns, so the shown image's width and height are the stored image's swapped. A
/// container that can't be read is not turned.
#[cfg(any(test, all(feature = "avif", not(target_arch = "wasm32"))))]
pub(super) fn quarter_turned(bytes: &[u8]) -> bool {
    let Some(container) = super::avifbox::Container::read(bytes) else { return false };
    let quarters = container.properties(container.primary, b"irot").filter_map(|irot| irot.first());
    // Odd when an odd number of the turns are odd ones.
    quarters.filter(|q| *q & 1 == 1).count() % 2 == 1
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
mod decoder {
    use std::collections::BTreeSet;

    use craft_image_codecs::{ChannelLayout, Cicp, CodecError, DecodeOptions, Format, Image, Limits, SampleType};
    use vectorcraft_color::cms::{IccProfile, Intent, ProfileKind};

    use super::super::avifbox::Container;
    use super::super::jp2read::boxes;
    use super::{UNREADABLE, UNSUPPORTED};

    /// `nclx` color primaries, ITU-T H.273: BT.2020 and Display P3 (SMPTE EG 432-1, D65). BT.709
    /// (sRGB) primaries, and the ones not named here, are read as sRGB.
    const BT2020_PRIMARIES: u16 = 9;
    const P3_PRIMARIES: u16 = 12;
    /// `nclx` transfer characteristics that share the BT.709 curve, ITU-T H.273: BT.709, BT.601 and
    /// BT.2020 at 10 and 12 bits.
    const BT709_TRANSFERS: [u16; 4] = [1, 6, 14, 15];

    /// Linear BT.2020 RGB to linear BT.709 RGB (both D65).
    const BT2020_TO_709: [[f32; 3]; 3] =
        [[1.660_491, -0.587_641_1, -0.072_849_9], [-0.124_550_5, 1.132_899_9, -0.008_349_4], [-0.018_150_8, -0.100_578_9, 1.118_729_7]];
    /// Linear Display P3 RGB to linear BT.709 RGB (both D65).
    const P3_TO_709: [[f32; 3]; 3] = [[1.224_940_2, -0.224_940_2, 0.0], [-0.042_056_9, 1.042_056_9, 0.0], [-0.019_637_6, -0.078_636_1, 1.098_273_7]];

    const TOO_LARGE: &str = "an image is too large to draw";

    /// The file's primary image within `limits`.
    fn picture(bytes: &[u8], limits: &Limits, keep_orientation: bool) -> Result<Image, CodecError> {
        craft_image_codecs::decode_as_with(Format::Avif, bytes, &DecodeOptions { limits: *limits, keep_orientation })
    }

    /// What to say of a file that can't be read.
    fn message(e: &CodecError) -> String {
        match e {
            CodecError::LimitExceeded(_) => TOO_LARGE,
            CodecError::Unsupported { .. } => UNSUPPORTED,
            _ => UNREADABLE,
        }
        .into()
    }

    /// Refuse an image when a grid of it, the color or the alpha one, lists more pixels of tiles
    /// than `limits` allow. A tile counts as often as a grid lists it, up to 65,536 times. The
    /// decoder decodes equal tiles once, skips the ones outside the image, and allows the others
    /// four times the pixels of `limits` together.
    ///
    /// All the tiles of a grid have the size of the first; the decoder stops at one that hasn't. The
    /// size that tile declares (`ispe`, which every image item must have) is counted first, before
    /// anything is decoded. The decoder doesn't compare it with a tile's picture as it does for a
    /// single picture, so each grid's first tile is then decoded alone, which refuses one that
    /// declares another size than it has.
    fn check_grids(container: &Container, grids: &[Vec<u32>], limits: &Limits) -> Result<(), String> {
        for tiles in grids {
            let (w, h) = tiles.first().and_then(|tile| container.size(*tile)).ok_or(UNREADABLE)?;
            if (u64::from(w) * u64::from(h)).saturating_mul(tiles.len() as u64) > limits.max_pixels {
                return Err(TOO_LARGE.into());
            }
        }
        for tile in grids.iter().filter(|tiles| tiles.len() > 1).filter_map(|tiles| tiles.first()) {
            match picture(&container.only(*tile).ok_or(UNREADABLE)?, limits, true) {
                // A coding the decoder doesn't read, which it says of the grid too, or, once the
                // size has been compared, a color matrix that the grid's own `nclx` box may replace.
                Ok(_) | Err(CodecError::Unsupported { .. }) => {}
                Err(e) => return Err(message(&e)),
            }
        }
        Ok(())
    }

    pub(super) fn decode(bytes: &[u8], max_alloc: u64) -> Result<(image::RgbaImage, Option<(f64, f64)>), String> {
        // A sequence without a still image has a `moov` box and no `meta` box.
        let has = |kind| boxes(bytes).any(|(t, _)| t == kind);
        if has(b"moov") && !has(b"meta") {
            return Err(UNSUPPORTED.into());
        }
        let container = Container::read(bytes).ok_or(UNREADABLE)?;
        let parts = container.parts().ok_or(UNREADABLE)?;
        // Each item once, however often a grid lists it.
        let items: BTreeSet<_> = parts.images.iter().chain(parts.grids.iter().flatten()).collect();
        if items.into_iter().any(|item| container.layered(*item)) {
            return Err(UNSUPPORTED.into());
        }
        // Several copies of the image are held at once: two of 16-bit samples whatever the file's
        // bit depth, and for PQ and HLG images one of them with an 8-bit one, when the file has 8
        // bits, and two in 32-bit floating point. A deeper file counts the 8-bit one too, since its
        // boxes can declare another bit depth than its AV1 data has. The 8-bit RGBA pixels made
        // here take less than what the decoder has let go by then. Without an `nclx` box only the
        // AV1 data says whether an image is PQ or HLG, so it counts as one. The AV1 decoder keeps
        // to a memory budget of its own, which holds a dozen pictures.
        let bytes_per_sample = match container.transfer(container.primary) {
            Some(16 | 18) | None => 2 + 1 + 4 + 4,
            Some(_) => 2 + 2,
        };
        // An image without an alpha image has three channels.
        let bytes_per_pixel = bytes_per_sample * if parts.images.len() > 1 { 4 } else { 3 };
        let limits = Limits { max_pixels: max_alloc / bytes_per_pixel, ..Limits::default() };
        check_grids(&container, &parts.grids, &limits)?;
        let image = picture(bytes, &limits, false).map_err(|e| message(&e))?;
        let (w, h) = (image.width(), image.height());
        let too_large = || format!("an image of {w} × {h} pixels is too large to draw");
        let pixels = u64::from(w).checked_mul(u64::from(h)).ok_or_else(too_large)?;
        let rgba_size = pixels.checked_mul(4).ok_or_else(too_large)?;
        if pixels == 0 || rgba_size > max_alloc {
            return Err(too_large());
        }
        let has_alpha = match image.layout() {
            ChannelLayout::Rgb => false,
            ChannelLayout::Rgba => true,
            _ => return Err(UNSUPPORTED.into()),
        };
        let stride = if has_alpha { 4 } else { 3 };
        let sample = image.sample_type();
        let width = match sample {
            SampleType::U8 => 1,
            SampleType::U16 => 2,
            SampleType::F32 => 4,
            _ => return Err(UNSUPPORTED.into()),
        };
        let cicp = image.cicp;
        // The decoder gives PQ and HLG images as linear light, 1.0 at SDR reference white.
        let linear = cicp.is_some_and(|c| c.transfer == Cicp::TRANSFER_LINEAR);
        let bt709 = cicp.is_some_and(|c| BT709_TRANSFERS.contains(&c.transfer));
        let matrix = cicp.and_then(|c| match c.primaries {
            BT2020_PRIMARIES => Some(BT2020_TO_709),
            P3_PRIMARIES => Some(P3_TO_709),
            _ => None,
        });
        // An ICC profile describes the samples as they are stored. PQ and HLG samples, the ones that
        // come as floating point, were already made linear, so a profile would convert them twice.
        let stored = sample != SampleType::F32;
        // A grid without color information of its own has its tiles'.
        let tile = parts.tile.filter(|_| container.properties(container.primary, b"colr").next().is_none());
        let icc = image.icc.as_deref().or_else(|| container.icc(tile?));
        let profile = icc.filter(|_| stored).and_then(|icc| IccProfile::from_bytes(None, icc).ok()).filter(|p| p.kind == ProfileKind::Rgb);
        // The perceptual table (`A2B0`) is the default of a profile without one for the intent
        // asked for (ICC.1:2022 §8.10.2). A profile that converts with neither intent converts
        // nothing, so the `nclx` box counts.
        let profile = profile.and_then(|profile| {
            let converts = |intent: &Intent| profile.to_srgb_into(&[0.0; 3], *intent).is_some();
            let intent = [Intent::RelativeColorimetric, Intent::Perceptual].into_iter().find(converts)?;
            Some((profile, intent))
        });
        let read = |s: &[u8]| -> f32 {
            match sample {
                SampleType::U8 => f32::from(s.first().copied().unwrap_or(0)) / 255.0,
                SampleType::U16 => f32::from(u16::from_ne_bytes([s.first().copied().unwrap_or(0), s.get(1).copied().unwrap_or(0)])) / 65535.0,
                _ => s.get(..4).and_then(|b| <[u8; 4]>::try_from(b).ok()).map_or(0.0, f32::from_ne_bytes),
            }
        };
        let mut rgba = Vec::with_capacity(usize::try_from(rgba_size).map_err(|_| too_large())?);
        let data = image.data();
        let pixel_bytes = stride * width;
        if data.len() < usize::try_from(pixels).map_err(|_| too_large())?.saturating_mul(pixel_bytes) {
            return Err(UNREADABLE.into());
        }
        for px in data.chunks_exact(pixel_bytes) {
            let at = |i: usize| read(px.get(i * width..).unwrap_or_default());
            let device = [at(0), at(1), at(2)];
            let rgb = if let Some((profile, intent)) = profile.as_ref() {
                profile.to_srgb_into(&device, *intent).unwrap_or(device)
            } else if linear || bt709 || matrix.is_some() {
                let light = if linear {
                    device
                } else if bt709 {
                    device.map(decode_bt709)
                } else {
                    device.map(decode_srgb)
                };
                matrix.map_or(light, |m| mul(m, light)).map(encode_srgb)
            } else {
                device
            };
            let [r, g, b] = rgb.map(to_u8);
            let a = if has_alpha { to_u8(at(3)) } else { 255 };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
        let ppi = image.meta.exif.as_deref().and_then(vectorcraft_doc::ppi::tiff).filter(vectorcraft_doc::ppi::in_range);
        let ppi = ppi.map(|(x, y)| if super::quarter_turned(bytes) { (y, x) } else { (x, y) });
        let img = image::RgbaImage::from_raw(w, h, rgba).ok_or(UNREADABLE)?;
        Ok((img, ppi))
    }

    fn mul(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
        m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
    }

    /// The sRGB curve (IEC 61966-2-1), encoded value to linear light.
    fn decode_srgb(v: f32) -> f32 {
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }

    /// The BT.709 curve (ITU-R BT.709-6, item 1.2), encoded value to linear light.
    fn decode_bt709(v: f32) -> f32 {
        if v < 0.081 { v / 4.5 } else { ((v + 0.099) / 1.099).powf(1.0 / 0.45) }
    }

    /// Linear light to the sRGB curve, clipped to the SDR range.
    fn encode_srgb(v: f32) -> f32 {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
    }

    fn to_u8(v: f32) -> u8 {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        (v * 255.0).round() as u8
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn matrices_keep_white_white() {
            for m in [BT2020_TO_709, P3_TO_709] {
                for c in mul(m, [1.0; 3]) {
                    assert!((c - 1.0).abs() < 1e-4, "{c}");
                }
            }
        }

        #[test]
        fn srgb_curve_round_trips() {
            for i in 0..=255u8 {
                let v = f32::from(i) / 255.0;
                assert_eq!(to_u8(encode_srgb(decode_srgb(v))), i);
            }
        }
    }
}
