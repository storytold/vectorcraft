//! Images decoded through craft-image-codecs as the image crate gave them (#778): File › Open and
//! Place, SVG import, and embedded and linked images read their pixels with [`decode_image`] and
//! [`decode_within`], and size them from their header with [`decoded_layout`]. The renderer reads
//! them at 8 bits a sample with [`decode_drawn`], and sizes them with [`drawn_layout`].
//! Code that wants craft-image-codecs's own image decodes stored bytes with [`decode_stored`].
//! All of them refuse AVIF files ([`refused`]).

use std::ops::Range;

/// The error for a format these functions don't read though craft-image-codecs may: AVIF. File ›
/// Open and Place read AVIF files with their own reader, which applies the container's color
/// description and stores the image as PNG, so no document holds AVIF bytes. A build with that
/// reader turns on craft-image-codecs's AVIF decoder for every caller; without this check, bytes
/// from an SVG, a material or a document file would show with unconverted colors, and only in the
/// builds that have the decoder.
fn refused(format: craft_image_codecs::Format) -> Result<(), craft_image_codecs::CodecError> {
    if format == craft_image_codecs::Format::Avif {
        let reason = "only File › Open and File › Place read AVIF images".into();
        return Err(craft_image_codecs::CodecError::Unsupported { format, reason });
    }
    Ok(())
}

/// `bytes` decoded within `limits` in the format they are in, as [`craft_image_codecs::decode_with`]
/// decodes them, except that AVIF is refused: for the bytes of an image a document stores, and for
/// other files that are not read by File › Open or Place. The pixels are as stored, which is how an
/// image is drawn: an EXIF or TIFF orientation does not turn them.
pub fn decode_stored(bytes: &[u8], limits: &craft_image_codecs::Limits) -> Result<craft_image_codecs::Image, craft_image_codecs::CodecError> {
    let format = craft_image_codecs::detect(bytes).ok_or(craft_image_codecs::CodecError::UnknownFormat)?;
    refused(format)?;
    let opts = craft_image_codecs::DecodeOptions { limits: *limits, keep_orientation: true };
    craft_image_codecs::decode_as_with(format, bytes, &opts)
}

/// PNG, JPEG, WebP or TIFF file `bytes` with its EXIF or TIFF orientation set to 1 and its pixels
/// and other data as they were, animation frames and other pages included, so that other programs
/// show it as stored, as the canvas does. `None` for a file without an orientation that turns it
/// and for other formats.
pub fn without_orientation(bytes: &[u8]) -> Option<Vec<u8>> {
    use craft_image_codecs::{Format, exif_orientation, upright_exif};
    let format = craft_image_codecs::detect(bytes)?;
    let blocks: Vec<Range<usize>> = match format {
        Format::Tiff => return crate::cmyk::tiff_without_orientation(bytes),
        Format::Png => png_blocks(bytes, b"eXIf", b"IEND").collect(),
        Format::Jpeg => jpeg_exif_blocks(bytes).collect(),
        Format::WebP => webp_exif_blocks(bytes).collect(),
        _ => return None,
    };
    let mut out = None;
    for block in blocks {
        let exif = bytes.get(block.clone())?;
        if exif_orientation(exif) == 1 {
            continue;
        }
        let upright = upright_exif(exif);
        let out = out.get_or_insert_with(|| bytes.to_vec());
        if format == Format::Png {
            let crc = crate::ppi::crc32(&[b"eXIf", &upright]).to_be_bytes();
            out.get_mut(block.end..block.end + crc.len())?.copy_from_slice(&crc);
        }
        out.get_mut(block)?.copy_from_slice(&upright);
    }
    out
}

/// Data ranges of the chunks of type `name` with valid CRCs in PNG `bytes`. Stops at the first chunk of
/// type `until`, at `IEND` or at a truncated chunk.
pub(crate) fn png_blocks<'a>(bytes: &'a [u8], name: &'a [u8; 4], until: &'a [u8; 4]) -> impl Iterator<Item = Range<usize>> + 'a {
    // Past the signature. Each chunk has its length and type before its data, and a CRC after it.
    let mut at = 8;
    let chunks = crate::ppi::png_chunks(bytes).take_while(move |(kind, _)| *kind != until && *kind != b"IEND");
    let blocks = chunks.map_while(move |(kind, data)| {
        let start = at + 8;
        let end = start + data.len();
        at = end + 4;
        let crc = bytes.get(end..at)?;
        Some((kind == name && crc == crate::ppi::crc32(&[kind, data]).to_be_bytes()).then_some(start..end))
    });
    blocks.flatten()
}

/// Where the data of the `EXIF` chunks of WebP `bytes` is, up to the end of its RIFF container or a
/// chunk that is cut off.
pub(crate) fn webp_exif_blocks(bytes: &[u8]) -> impl Iterator<Item = Range<usize>> {
    let len = bytes.get(4..8).and_then(|len| len.try_into().ok()).map_or(0, u32::from_le_bytes) as usize;
    // The container's length counts what follows it.
    let bytes = bytes.get(..len.saturating_add(8)).unwrap_or(bytes);
    // Past the RIFF header. A chunk of an odd length has a byte of padding.
    let mut at = 12;
    std::iter::from_fn(move || {
        while let Some(&[a, b, c, d, l0, l1, l2, l3]) = bytes.get(at..at + 8) {
            let start = at + 8;
            let len = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
            let end = start.checked_add(len).filter(|end| *end <= bytes.len())?;
            at = end + len % 2;
            if [a, b, c, d] == *b"EXIF" {
                return Some(start..end);
            }
        }
        None
    })
}

/// Where the EXIF blocks of JPEG `bytes` are: the contents of its APP1 segments that start with
/// `Exif`, up to the start of the scan or to the first segment that can't be read.
pub(crate) fn jpeg_exif_blocks(bytes: &[u8]) -> impl Iterator<Item = Range<usize>> {
    let mut at = 2;
    std::iter::from_fn(move || {
        while bytes.get(at) == Some(&0xff) {
            match bytes.get(at + 1) {
                // A fill byte before the marker.
                Some(0xff) => at += 1,
                // TEM and the restart markers have no length.
                Some(0x01 | 0xd0..=0xd7) => at += 2,
                // The end of the image, or the start of the scan.
                Some(0xd9 | 0xda) | None => break,
                Some(marker) => {
                    let &[hi, lo] = bytes.get(at + 2..at + 4)? else { return None };
                    let start = at + 4;
                    let end = at + 2 + usize::from(u16::from_be_bytes([hi, lo]));
                    let segment = bytes.get(start..end)?;
                    at = end;
                    if *marker == 0xe1 && segment.starts_with(b"Exif\0\0") {
                        return Some(start..end);
                    }
                }
            }
        }
        None
    })
}

thread_local! {
    /// Images [`decode_image`], [`decode_drawn`] and [`decode_tiff_with_photoshop_layers`] have
    /// decoded, or tried, on this thread, and those of [`note_decode`] ([`decodes`]).
    static DECODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many images [`decode_image`], [`decode_drawn`] and [`decode_tiff_with_photoshop_layers`] have
/// decoded on this thread so far, with those told to [`note_decode`], failed decodes included. Images
/// other threads decode are not counted.
pub fn decodes() -> u64 {
    DECODES.with(std::cell::Cell::get)
}

/// Counts an image that another decoder reads on this thread, for [`decodes`].
pub fn note_decode() {
    DECODES.with(|n| n.set(n.get() + 1));
}

/// Decoded pixels, as stored and as the image crate gave them, and the ICC profile the file embeds.
pub type DecodedImage = (image::DynamicImage, Option<Vec<u8>>);

/// `bytes` decoded as `format` within `allowance` bytes, the pixels as stored (not turned
/// upright) and as the image crate gave them ([`dynamic`]), with the ICC profile the file embeds.
/// File › Open and Place, SVG import, and embedded and linked images read images with it.
pub fn decode_image(format: craft_image_codecs::Format, bytes: &[u8], allowance: u64) -> Result<DecodedImage, craft_image_codecs::CodecError> {
    decoded_image(decode_source(format, bytes, allowance)?)
}

/// `bytes` decoded as [`decode_image`] decodes them, for the renderer: in sRGB, converted from the
/// gray or RGB ICC profile the file embeds ([`crate::source_icc::in_srgb`]), and with 16-bit gray and
/// RGB samples made 8-bit in the buffer they were decoded to. [`drawn_layout`] says what that takes.
pub fn decode_drawn(format: craft_image_codecs::Format, bytes: &[u8], allowance: u64) -> Result<image::DynamicImage, craft_image_codecs::CodecError> {
    use craft_image_codecs::{ChannelLayout as L, SampleType as S};
    let mut img = decode_source(format, bytes, allowance)?;
    let layout = img.layout();
    if img.sample_type() == S::U16 && matches!(layout, L::Gray | L::GrayA | L::Rgb | L::Rgba) {
        let (w, h) = img.dimensions();
        let icc = img.icc.take();
        let profile = crate::source_icc::source_profile(icc.as_deref(), matches!(layout, L::Rgb | L::Rgba));
        let data = crate::source_icc::eight_bit_srgb(img.into_data(), layout.channels(), profile.as_ref());
        img = craft_image_codecs::Image::from_raw(w, h, layout, S::U8, data)?;
    }
    decoded_image(img).map(|(img, icc)| crate::source_icc::in_srgb(img, icc.as_deref()))
}

/// The two Photoshop tags associated with a selected TIFF image containing layers.
pub struct TiffPhotoshopLayers {
    /// Tag 37724, carrying the Photoshop layers.
    pub layers: Vec<u8>,
    /// Tag 34377, carrying the Photoshop image resources.
    pub image_resources: Option<Vec<u8>>,
}

/// A decoded TIFF image ([`decode_tiff_with_photoshop_layers`]).
pub struct DecodedTiff {
    /// The pixels and the ICC profile, as [`decode_image`] gives them.
    pub image: DecodedImage,
    /// The Photoshop layer data of the same directory.
    pub photoshop: Option<TiffPhotoshopLayers>,
    /// Whether the file ends before some of the image's strips or tiles, which are left empty.
    pub cut_short: bool,
}

/// The TIFF pixels and optional Photoshop layer data from the same selected directory.
pub fn decode_tiff_with_photoshop_layers(bytes: &[u8], allowance: u64) -> Result<DecodedTiff, craft_image_codecs::CodecError> {
    let mut image = decode_source(craft_image_codecs::Format::Tiff, bytes, allowance)?;
    let photoshop =
        image.meta.photoshop_layers.take().map(|layers| TiffPhotoshopLayers { layers, image_resources: image.meta.photoshop_resources.take() });
    let cut_short = image.warnings.iter().any(|w| matches!(w, craft_image_codecs::DecodeWarning::Truncated { .. }));
    Ok(DecodedTiff { image: decoded_image(image)?, photoshop, cut_short })
}

/// Image `bytes` as the codec decodes them, with floating-point gray samples made 16-bit, so that they
/// stay gray and their gray ICC profile applies to them.
fn decode_source(
    format: craft_image_codecs::Format,
    bytes: &[u8],
    allowance: u64,
) -> Result<craft_image_codecs::Image, craft_image_codecs::CodecError> {
    refused(format)?;
    note_decode();
    let opts = craft_image_codecs::DecodeOptions {
        limits: craft_image_codecs::Limits { max_width: u32::MAX, max_height: u32::MAX, max_pixels: u64::MAX, max_alloc: allowance },
        keep_orientation: true,
    };
    let mut img = craft_image_codecs::decode_as_with(format, bytes, &opts)?;
    let layout = img.layout();
    if layout.is_gray() && img.sample_type().is_float() {
        // The metadata can hold a file's layers, which the conversion would copy.
        let meta = std::mem::take(&mut img.meta);
        img = img.convert(layout, craft_image_codecs::SampleType::U16);
        img.meta = meta;
    }
    Ok(img)
}

fn decoded_image(mut img: craft_image_codecs::Image) -> Result<DecodedImage, craft_image_codecs::CodecError> {
    let icc = img.icc.take();
    let img = dynamic(img).ok_or_else(|| craft_image_codecs::CodecError::InvalidImage("the decoded samples don't fit the image".into()))?;
    Ok((img, icc))
}

/// `bytes` decoded within `max` bytes, counted as the file's samples and as RGBA (#1717), the
/// pixels as stored and as the image crate gave them, with the ICC profile the file embeds.
/// Image blobs read their pixels with it. `Ok(None)` when they would take more than `max` as
/// samples or as RGBA (the header alone decides; the pixels are not read). `Err` when the bytes
/// aren't an image the decoder reads, including a file whose header fits the allowance but whose
/// pixels can't be decoded (a cut-short file, or one the decoder refuses as a decompression bomb).
pub fn decode_within(bytes: &[u8], max: u64) -> Result<Option<DecodedImage>, craft_image_codecs::CodecError> {
    let format = craft_image_codecs::detect(bytes).ok_or(craft_image_codecs::CodecError::UnknownFormat)?;
    refused(format)?;
    if exceeds_decode_limit(bytes, format, max)? {
        return Ok(None);
    }
    decode_image(format, bytes, max).map(Some)
}

/// Whether the samples or RGBA pixels would exceed the decode allowance.
pub(crate) fn exceeds_decode_limit(bytes: &[u8], format: craft_image_codecs::Format, max: u64) -> Result<bool, craft_image_codecs::CodecError> {
    let (w, h, per_pixel) =
        decoded_layout(bytes, format).ok_or_else(|| craft_image_codecs::CodecError::InvalidImage("the image's size can't be read".into()))?;
    let pixels = u64::from(w) * u64::from(h);
    Ok(pixels.saturating_mul(per_pixel) > max || pixels.saturating_mul(4) > max)
}

/// Keeps 8- and 16-bit integer gray, gray with alpha, RGB and RGBA. Converts all other samples,
/// including floating-point RGB, to 8-bit RGBA.
fn dynamic(img: craft_image_codecs::Image) -> Option<image::DynamicImage> {
    use craft_image_codecs::{ChannelLayout as L, SampleType as S};
    use image::{DynamicImage as D, ImageBuffer as B};
    let (w, h) = img.dimensions();
    Some(match (img.layout(), img.sample_type()) {
        (L::Gray, S::U8) => D::ImageLuma8(B::from_raw(w, h, img.into_data())?),
        (L::GrayA, S::U8) => D::ImageLumaA8(B::from_raw(w, h, img.into_data())?),
        (L::Rgb, S::U8) => D::ImageRgb8(B::from_raw(w, h, img.into_data())?),
        (L::Rgba, S::U8) => D::ImageRgba8(B::from_raw(w, h, img.into_data())?),
        (layout @ (L::Gray | L::GrayA | L::Rgb | L::Rgba), S::U16) => {
            let v = img.to_u16_samples()?;
            match layout {
                L::Gray => D::ImageLuma16(B::from_raw(w, h, v)?),
                L::GrayA => D::ImageLumaA16(B::from_raw(w, h, v)?),
                L::Rgb => D::ImageRgb16(B::from_raw(w, h, v)?),
                _ => D::ImageRgba16(B::from_raw(w, h, v)?),
            }
        }
        _ => D::ImageRgba8(B::from_raw(w, h, img.to_rgba8())?),
    })
}

/// What drawing an image takes for each of its pixels ([`drawn_layout`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawnLayout {
    /// The bytes a pixel takes decoded, as [`decoded_layout`] gives them.
    pub samples: u64,
    /// The most bytes a pixel takes at once while the samples [`decode_drawn`] gives become
    /// premultiplied 8-bit RGBA: 8-bit RGBA is premultiplied in its own buffer, and samples of any
    /// other kind count beside their RGBA.
    pub held: u64,
    /// The same for a shrunk image. Opaque integer gray and RGB samples can shrink before RGBA conversion.
    pub shrunk: u64,
    /// The most bytes a pixel takes as it is scaled: the samples [`decode_drawn`] gives when the image is
    /// known to be opaque, and otherwise 8-bit RGBA.
    pub scaled: u64,
    /// The most bytes a pixel of the shrunk image takes at once while it becomes premultiplied 8-bit
    /// RGBA: 4 when it is 8-bit RGBA already, and otherwise its samples beside their RGBA.
    pub premultiplied: u64,
}

impl DrawnLayout {
    /// The most bytes held at once while an image of `size` pixels is decoded and made RGBA, shrunk to
    /// `to` pixels in between when that is given. Shrinking it with the triangle filter
    /// ([`crate::resample::resized`]) holds the two sizes beside each other, and a few megabytes more
    /// that don't count.
    pub fn held_for(&self, size: (u32, u32), to: Option<(u32, u32)>) -> u64 {
        let pixels = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
        let whole = pixels(size);
        let Some(small) = to.map(pixels) else { return whole.saturating_mul(self.held) };
        let decoded = whole.saturating_mul(self.shrunk);
        let scaled = whole.saturating_add(small).saturating_mul(self.scaled);
        // More than the two sizes hold when the samples take less than their RGBA, or when `to` has more
        // pixels than the image.
        let made = small.saturating_mul(self.premultiplied);
        decoded.max(scaled).max(made)
    }
}

/// The most bytes held at once while `img`, decoded already, is made RGBA, shrunk to `to` pixels in
/// between when that is given ([`DrawnLayout::held_for`]). It shrinks in its own samples unless some of
/// its pixels are clear: then it becomes 8-bit RGBA first.
pub fn held_to_draw(img: &image::DynamicImage, to: Option<(u32, u32)>) -> u64 {
    let samples = u64::from(img.color().bytes_per_pixel());
    let rgba8 = matches!(img, image::DynamicImage::ImageRgba8(_));
    let held = if rgba8 { samples } else { samples + 4 };
    let as_it_is = to.is_none() || crate::resample::opaque(img);
    let (shrunk, scaled) = if as_it_is { (samples, samples) } else { (held, 4) };
    let premultiplied = if rgba8 || !as_it_is { 4 } else { scaled + 4 };
    DrawnLayout { samples, held, shrunk, scaled, premultiplied }.held_for((img.width(), img.height()), to)
}

/// What the header of an image says of the alpha its decoded samples have.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Alpha {
    /// None: they are gray or RGB.
    None,
    /// They are RGBA.
    Rgba,
    /// They are gray with alpha or inks, or the header doesn't say.
    Other,
}

/// What drawing image `bytes` takes for each pixel, read from its header. An image whose header
/// doesn't say that its samples are RGBA counts a copy of them, though it may turn out to need none.
pub fn drawn_layout(bytes: &[u8], format: craft_image_codecs::Format) -> Option<DrawnLayout> {
    let ((_, _, samples), alpha) = sample_layout(bytes, format)?;
    let held = if alpha == Alpha::Rgba && samples == 4 { samples } else { samples + 4 };
    let (shrunk, scaled) = if alpha == Alpha::None {
        // Gray has one sample a pixel and RGB has three, so an even number of bytes is that of 16-bit
        // samples. [`decode_drawn`] makes those 8-bit.
        let scaled = if samples.is_multiple_of(2) { samples / 2 } else { samples };
        (samples.max(4), scaled)
    } else {
        (held, 4)
    };
    let premultiplied = if alpha == Alpha::Rgba { 4 } else { scaled + 4 };
    Some(DrawnLayout { samples, held, shrunk, scaled, premultiplied })
}

/// Reads the image size and bytes per pixel from its headers. Counts samples as the codec decodes
/// them, before [`dynamic`] converts them. For a PNG that inspection cannot read, uses `IHDR` and
/// any `tRNS` before the pixels. Formats whose headers give only the size count as RGBA.
pub fn decoded_layout(bytes: &[u8], format: craft_image_codecs::Format) -> Option<(u32, u32, u64)> {
    sample_layout(bytes, format).map(|(layout, _)| layout)
}

/// Whether PNG `bytes` hold a transparent color, or a palette with alpha: the decoded pixels have an
/// alpha sample then.
pub fn png_transparency(bytes: &[u8]) -> bool {
    crate::ppi::png_chunks(bytes).take_while(|(kind, _)| *kind != b"IDAT").any(|(kind, _)| kind == b"tRNS")
}

/// Whether the TIFF has float samples and whether its only extra sample is alpha.
fn tiff_samples(bytes: &[u8]) -> (bool, bool) {
    use craft_image_codecs::ExtraSampleKind as E;
    let Ok(info) = craft_image_codecs::tiff_info(bytes) else { return (false, false) };
    info.default_page().and_then(|n| info.pages.get(n)).map_or((false, false), |p| {
        let alpha = matches!(p.extra_samples[..], [E::AssociatedAlpha | E::UnassociatedAlpha]);
        (p.sample_format == 3, alpha)
    })
}

/// [`decoded_layout`], and the alpha of the samples.
fn sample_layout(bytes: &[u8], format: craft_image_codecs::Format) -> Option<((u32, u32, u64), Alpha)> {
    if let Some(i) = craft_image_codecs::inspect_raster(bytes).ok().flatten() {
        return Some(inspected_layout(bytes, format, &i));
    }
    if format != craft_image_codecs::Format::Png {
        let (channels, alpha) = match craft_image_codecs::webp_probe::has_alpha(bytes) {
            Ok(true) => (4, Alpha::Rgba),
            Ok(false) => (3, Alpha::None),
            Err(_) => (4, Alpha::Other),
        };
        return crate::header_size(bytes).map(|(w, h)| ((w, h, channels), alpha));
    }
    png_header_layout(bytes)
}

/// [`sample_layout`] of an image whose header reads as `i`.
fn inspected_layout(bytes: &[u8], format: craft_image_codecs::Format, i: &craft_image_codecs::RasterInspection) -> ((u32, u32, u64), Alpha) {
    use craft_image_codecs::{Format as F, RasterColorType as T};
    let transparent = format == F::Png && png_transparency(bytes);
    let (floats, extra_is_alpha) = if format == F::Tiff { tiff_samples(bytes) } else { (false, false) };
    let sample = match i.bits_per_sample {
        0..=8 => 1,
        _ if floats && i.bits_per_sample > 16 => 4,
        _ => 2,
    };
    let stored = u64::from(i.channels.max(1));
    let (channels, alpha) = match i.color_type {
        _ if format == F::Gif => (4, Alpha::Rgba),
        T::Rgba => (stored, Alpha::Rgba),
        T::Indexed | T::Rgb if transparent => (4, Alpha::Rgba),
        T::Bitmap | T::Gray if transparent => (2, Alpha::Other),
        T::Indexed if stored == 2 && i.bits_per_sample == 8 && extra_is_alpha => (4, Alpha::Rgba),
        T::Indexed => (3, if stored == 1 { Alpha::None } else { Alpha::Other }),
        T::Bitmap => (1, if stored == 1 { Alpha::None } else { Alpha::Other }),
        T::Gray if stored == 1 => (1, Alpha::None),
        T::Rgb if stored == 3 => (3, Alpha::None),
        T::Rgb if stored == 4 && extra_is_alpha => (4, Alpha::Rgba),
        _ => (stored, Alpha::Other),
    };
    let alpha = if floats { Alpha::Other } else { alpha };
    ((i.width, i.height, channels * sample), alpha)
}

/// Reads [`sample_layout`] from the PNG's `IHDR` and any `tRNS` before the pixels.
fn png_header_layout(bytes: &[u8]) -> Option<((u32, u32, u64), Alpha)> {
    if bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let be = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let (depth, color) = (*bytes.get(24)?, *bytes.get(25)?);
    let (channels, alpha) = match (color, png_transparency(bytes)) {
        (2 | 3, true) | (6, _) => (4, Alpha::Rgba),
        (0, true) | (4, _) => (2, Alpha::Other),
        // The file may end before its transparency chunk.
        (0, false) => (1, Alpha::Other),
        (2 | 3, false) => (3, Alpha::Other),
        _ => return None,
    };
    Some(((be(16)?, be(20)?, channels * if depth == 16 { 2 } else { 1 }), alpha))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    use vectorcraft_color::cms;

    /// The renderer reads 16-bit samples at 8 bits: the values the 16-bit image has once it is
    /// converted from its profile and rounded, also past the pixels converted at a time.
    #[test]
    fn sixteen_bit_samples_are_drawn_from_eight_bits_after_their_conversion() {
        let (w, h) = (3_001, 3);
        let wide = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        for (layout, icc) in [
            (ChannelLayout::Gray, None),
            (ChannelLayout::GrayA, None),
            (ChannelLayout::Rgb, Some(&wide)),
            (ChannelLayout::Rgba, Some(&wide)),
            (ChannelLayout::Rgba, None),
        ] {
            let samples: Vec<u16> = (0..w * h * layout.channels() as u32).map(|i| (i.wrapping_mul(40_503) >> 3) as u16).collect();
            let mut image = Image::from_u16(w, h, layout, &samples).unwrap();
            image.icc = icc.cloned();
            let png = encode(&image, Format::Png, &EncodeOptions::default()).unwrap();
            let (deep, profile) = decode_image(Format::Png, &png, u64::MAX).unwrap();
            assert_eq!(profile.is_some(), icc.is_some(), "{layout:?}");
            let stored = deep.to_rgba8();
            let want = crate::source_icc::in_srgb(deep, profile.as_deref()).to_rgba8();
            let got = decode_drawn(Format::Png, &png, u64::MAX).unwrap();
            assert_eq!(got.as_bytes().len(), samples.len(), "{layout:?}: a byte a sample");
            assert!(got.to_rgba8() == want, "{layout:?}");
            assert!(crate::source_icc::shown_rgba8(&image) == *want.as_raw(), "{layout:?}: exports write what is drawn");
            assert_eq!(want != stored, icc.is_some(), "{layout:?}: the profile changes the colors");
        }
    }

    /// Floating-point gray samples, with and without alpha, decode to 16-bit gray with the file's
    /// gray profile and are drawn through it, as the 16-bit image of the same values is.
    #[test]
    fn floating_point_gray_keeps_its_gray_profile() {
        // The gray profile with a gamma of 1, in unsigned 8.8 fixed point.
        let mut linear = cms::icc_bytes(cms::GRAY).unwrap().to_vec();
        let be = |icc: &[u8], at: usize| u32::from_be_bytes(icc[at..at + 4].try_into().unwrap()) as usize;
        let entry = (0..be(&linear, 128)).map(|i| 132 + i * 12).find(|&i| &linear[i..i + 4] == b"kTRC").unwrap();
        let start = be(&linear, entry + 4);
        linear[entry + 8..entry + 12].copy_from_slice(&14u32.to_be_bytes());
        linear[start..start + 14].copy_from_slice(b"curv\0\0\0\0\0\0\0\x01\x01\0");
        // A gray so dark that converting it from 8 bits gives another one.
        for (layout, sample, pixel) in [
            (ChannelLayout::Gray, SampleType::F32, &[0.002][..]),
            (ChannelLayout::GrayA, SampleType::F32, &[0.002, 0.5]),
            (ChannelLayout::Gray, SampleType::F16, &[0.002]),
        ] {
            let float = Image::from_normalized(3, 2, layout, sample, &pixel.repeat(6)).unwrap();
            let tiff = |image: &Image, icc: Option<&[u8]>| {
                let image = image.clone().with_icc(icc.map(<[u8]>::to_vec));
                if image.sample_type() == SampleType::F16 {
                    half_float_tiff(&image)
                } else {
                    encode(&image, Format::Tiff, &EncodeOptions::default()).unwrap()
                }
            };
            let file = tiff(&float, Some(&linear));
            let source = decode_stored(&file, &Default::default()).unwrap();
            assert_eq!((source.layout(), source.sample_type()), (layout, sample));
            let (stored, icc) = decode_image(Format::Tiff, &file, u64::MAX).unwrap();
            let color = if layout == ChannelLayout::Gray { image::ColorType::L16 } else { image::ColorType::La16 };
            assert_eq!(stored.color(), color, "{layout:?} {sample:?}");
            assert_eq!(icc.as_deref(), Some(&linear[..]), "{layout:?} {sample:?}");
            let drawn = |file: &[u8]| decode_drawn(Format::Tiff, file, u64::MAX).unwrap().to_rgba8();
            let integer = float.convert(layout, SampleType::U16);
            assert_eq!(drawn(&file), drawn(&tiff(&integer, Some(&linear))), "{layout:?} {sample:?}");
            assert_ne!(drawn(&file), drawn(&tiff(&float, None)), "{layout:?} {sample:?}: the profile changes the gray");
            assert_eq!(crate::source_icc::shown_rgba8(&source), drawn(&file).into_raw(), "{layout:?} {sample:?}: exports write what is drawn");
        }
    }

    /// An uncompressed TIFF of the 16-bit floating-point gray samples of `image`, with its ICC profile.
    /// The encoder writes such samples as 32-bit ones, so their bits are encoded as integers and the
    /// SampleFormat tag (339) of the file is set to floating point (3).
    fn half_float_tiff(image: &Image) -> Vec<u8> {
        let (w, h) = image.dimensions();
        let bits = Image::from_raw(w, h, ChannelLayout::Gray, SampleType::U16, image.data().to_vec()).unwrap();
        let mut file = encode(&bits.with_icc(image.icc.clone()), Format::Tiff, &EncodeOptions::default()).unwrap();
        // The encoder writes the byte order of this computer.
        let short = |file: &[u8], at: usize| u16::from_ne_bytes([file[at], file[at + 1]]);
        let directory = u32::from_ne_bytes(file[4..8].try_into().unwrap()) as usize;
        let entries = usize::from(short(&file, directory));
        let entry = (0..entries).map(|i| directory + 2 + i * 12).find(|&at| short(&file, at) == 339).unwrap();
        assert_eq!(short(&file, entry + 8), 1, "integer samples");
        file[entry + 8..entry + 10].copy_from_slice(&3u16.to_ne_bytes());
        file
    }

    /// A 3 × 2 image of one value, encoded as `format`.
    fn plain(format: Format, layout: ChannelLayout, sample: SampleType) -> Vec<u8> {
        let image = Image::from_raw(3, 2, layout, sample, vec![71; 6 * layout.channels() * sample.bytes()]).unwrap();
        encode(&image, format, &EncodeOptions::default()).unwrap()
    }

    /// 8-bit RGBA is drawn from its own buffer, and other samples count beside their RGBA. An opaque
    /// integer image can shrink before it becomes RGBA.
    #[test]
    fn what_drawing_a_pixel_takes_counts_the_copy_made_of_it() {
        let layout = |format, channels, sample| {
            let l = drawn_layout(&plain(format, channels, sample), format).unwrap();
            [l.samples, l.held, l.shrunk]
        };
        assert_eq!(layout(Format::Png, ChannelLayout::Rgba, SampleType::U8), [4, 4, 4]);
        assert_eq!(layout(Format::Png, ChannelLayout::Rgba, SampleType::U16), [8, 12, 12]);
        assert_eq!(layout(Format::Png, ChannelLayout::GrayA, SampleType::U8), [2, 6, 6]);
        assert_eq!(layout(Format::Jpeg, ChannelLayout::Rgb, SampleType::U8), [3, 7, 4]);
        assert_eq!(layout(Format::Tiff, ChannelLayout::Cmyk, SampleType::U16), [8, 12, 12]);
        // The header of a WebP image says whether it has alpha.
        assert_eq!(layout(Format::WebP, ChannelLayout::Rgba, SampleType::U8), [4, 4, 4]);
        assert_eq!(layout(Format::WebP, ChannelLayout::Rgb, SampleType::U8), [3, 7, 4]);
        // A TIFF says that its fourth sample is alpha.
        assert_eq!(layout(Format::Tiff, ChannelLayout::Rgba, SampleType::U8), [4, 4, 4]);
    }

    /// Shrinking an image holds its samples beside the shrunk ones, and no less than decoding it or
    /// making the shrunk samples RGBA holds.
    #[test]
    fn what_shrinking_an_image_holds_counts_both_sizes() {
        let layout = |format, channels, sample| drawn_layout(&plain(format, channels, sample), format).unwrap();
        let size = (4_000, 3_000);
        let rgb = layout(Format::Png, ChannelLayout::Rgb, SampleType::U8);
        assert_eq!(rgb.held_for(size, None), 4_000 * 3_000 * 7, "at its own size");
        assert_eq!(rgb.held_for(size, Some((3_000, 2_000))), (4_000 * 3_000 + 3_000 * 2_000) * 3);
        let rgba = layout(Format::Png, ChannelLayout::Rgba, SampleType::U8);
        assert_eq!(rgba.held_for(size, Some((2_000, 1_500))), (4_000 * 3_000 + 2_000 * 1_500) * 4);
        // Decoding 16-bit RGBA holds more than shrinking the 8-bit RGBA made of it.
        let deep = layout(Format::Png, ChannelLayout::Rgba, SampleType::U16);
        assert_eq!(deep.held_for(size, Some((40, 30))), 4_000 * 3_000 * 12);
        // Fitted to a box that is wider and lower, the RGBA made of the result is the most.
        assert_eq!(rgb.held_for((100, 1_000), Some((5_000, 900))), 5_000 * 900 * 7);
    }

    /// The scaling budget counts eight-bit pixels after decoding sixteen-bit opaque samples.
    #[test]
    fn deep_opaque_images_scale_at_eight_bits() {
        let (from, to) = ((10, 10), Some((9, 10)));
        let rgb = plain(Format::Png, ChannelLayout::Rgb, SampleType::U16);
        let layout = drawn_layout(&rgb, Format::Png).unwrap();
        assert_eq!([layout.samples, layout.shrunk, layout.scaled, layout.premultiplied], [6, 6, 3, 7]);
        // Decoding holds 600 bytes, scaling holds 570, and conversion holds 630.
        assert_eq!(layout.held_for(from, to), 630);

        let gray = plain(Format::Png, ChannelLayout::Gray, SampleType::U16);
        let layout = drawn_layout(&gray, Format::Png).unwrap();
        assert_eq!([layout.samples, layout.shrunk, layout.scaled, layout.premultiplied], [2, 4, 1, 5]);
        // The decode budget is 400 bytes, scaling holds 190, and conversion holds 450.
        assert_eq!(layout.held_for(from, to), 450);
    }

    /// Pixels decoded already shrink in their own format, floats too. Those with clear pixels become RGBA
    /// first, beside their samples, and opaque ones with alpha don't.
    #[test]
    fn what_shrinking_decoded_pixels_holds_goes_by_their_format() {
        use image::DynamicImage as D;
        let held = |img: &D| held_to_draw(img, Some((20, 15)));
        let (whole, both) = (40 * 30, 40 * 30 + 20 * 15);
        assert_eq!(held(&D::new_rgb8(40, 30)), both * 3);
        assert_eq!(held(&D::new_rgb16(40, 30)), both * 6);
        assert_eq!(held(&D::new_rgb32f(40, 30)), both * 12);
        assert_eq!(held(&D::new_rgba8(40, 30)), both * 4);
        assert_eq!(held(&D::new_luma_a8(40, 30)), whole * 6, "clear");
        let opaque = D::ImageLumaA8(image::GrayAlphaImage::from_pixel(40, 30, image::LumaA([90, 255])));
        assert_eq!(held(&opaque), both * 2);
        // Shrunk by a little, the RGBA made of it counts more.
        assert_eq!(held_to_draw(&opaque, Some((39, 30))), 39 * 30 * 6);
        assert_eq!(held_to_draw(&D::new_rgba8(50, 2), None), 100 * 4, "in its own buffer");
        assert_eq!(held_to_draw(&D::new_luma8(50, 2), None), 100 * 5);
    }

    /// A shrunk image of 8-bit RGBA becomes premultiplied in its own buffer, and one of other samples
    /// counts them beside their RGBA. That is the most held when an image shrinks on one side and grows
    /// on the other, or when its samples are narrow.
    #[test]
    fn scaling_rgba_uses_one_output_buffer_for_premultiplication() {
        use image::DynamicImage as D;

        let from = (3, 2);
        let to = Some((2, 6));
        // Scaling holds 6 input and 12 output pixels, four bytes each. The 6 decoded pixels of 16-bit
        // samples take 8 bytes each, and count 4 more.
        for samples in [SampleType::U8, SampleType::U16] {
            let rgba = plain(Format::Png, ChannelLayout::Rgba, samples);
            assert_eq!(drawn_layout(&rgba, Format::Png).unwrap().held_for(from, to), 72, "{samples:?}");
        }
        assert_eq!(held_to_draw(&D::new_rgba8(3, 2), to), 72);

        let gray_alpha = D::ImageLumaA16(image::ImageBuffer::from_pixel(3, 2, image::LumaA([16_000, u16::MAX])));
        // Scaling holds 24 + 48 bytes. Conversion holds 48 + 48 bytes.
        assert_eq!(held_to_draw(&gray_alpha, to), 96);
        let gray_alpha = plain(Format::Png, ChannelLayout::GrayA, SampleType::U16);
        assert_eq!(drawn_layout(&gray_alpha, Format::Png).unwrap().held_for(from, to), 96);
        // Scaling holds 6 + 4 bytes of gray. Conversion holds 4 bytes of gray and 16 of RGBA.
        assert_eq!(held_to_draw(&D::new_luma8(3, 2), Some((2, 2))), 20);
    }

    /// An opaque float TIFF becomes RGBA before it is shrunk.
    #[test]
    fn an_opaque_float_tiff_counts_rgba_when_shrunk() {
        let float = plain(Format::Tiff, ChannelLayout::Rgb, SampleType::F32);
        assert_eq!(decoded_layout(&float, Format::Tiff), Some((3, 2, 12)));
        assert_eq!(drawn_layout(&float, Format::Tiff).unwrap().shrunk, 16);
    }

    /// A transparent gray value in a PNG adds an alpha sample to each pixel.
    #[test]
    fn a_png_header_counts_the_alpha_of_a_transparent_gray() {
        let gray = plain(Format::Png, ChannelLayout::Gray, SampleType::U8);
        assert_eq!(drawn_layout(&gray, Format::Png).map(|l| [l.samples, l.held, l.shrunk]), Some([1, 5, 4]));
        let keyed = with_png_transparency(&gray, &[0, 71]);
        let (decoded, _) = decode_image(Format::Png, &keyed, u64::MAX).unwrap();
        assert_eq!(decoded.as_bytes().len(), 6 * 2);
        assert_eq!(drawn_layout(&keyed, Format::Png).map(|l| [l.samples, l.held, l.shrunk]), Some([2, 6, 6]));
    }

    /// Adds a transparency chunk after the PNG header.
    fn with_png_transparency(png: &[u8], key: &[u8]) -> Vec<u8> {
        let mut chunk = [&b"tRNS"[..], key].concat();
        let mut crc = flate2::Crc::new();
        crc.update(&chunk);
        chunk.extend(crc.sum().to_be_bytes());
        [&png[..33], &(key.len() as u32).to_be_bytes()[..], &chunk[..], &png[33..]].concat()
    }

    /// Builds a one-pixel palette TIFF with an optional alpha sample.
    fn palette_tiff(depth: u32, alpha: bool, pixel: &[u8]) -> Vec<u8> {
        let entry_count = 10 + usize::from(alpha);
        let (channels, bits_per_sample) = if alpha { (2, depth | (depth << 16)) } else { (1, depth) };
        let color_map = (8 + 2 + entry_count * 12 + 4) as u32;
        let color_map_samples = 3 * (1 << depth);
        let strip = color_map + 2 * color_map_samples;
        let entries: [(u16, u16, u32, u32); 11] = [
            (256, 3, 1, 1),                         // ImageWidth
            (257, 3, 1, 1),                         // ImageLength
            (258, 3, channels, bits_per_sample),    // BitsPerSample
            (259, 3, 1, 1),                         // Compression: none
            (262, 3, 1, 3),                         // PhotometricInterpretation: palette
            (273, 4, 1, strip),                     // StripOffsets
            (277, 3, 1, channels),                  // SamplesPerPixel
            (278, 4, 1, 1),                         // RowsPerStrip
            (279, 4, 1, pixel.len() as u32),        // StripByteCounts
            (320, 3, color_map_samples, color_map), // ColorMap
            (338, 3, 1, 2),                         // ExtraSamples: unassociated alpha
        ];
        let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
        tiff.extend((entry_count as u16).to_le_bytes());
        for (tag, kind, count, value) in entries.into_iter().take(entry_count) {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(kind.to_le_bytes());
            tiff.extend(count.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }
        tiff.extend(0u32.to_le_bytes());
        tiff.resize(strip as usize, 0);
        tiff.extend_from_slice(pixel);
        tiff
    }

    /// A palette TIFF with an alpha sample after each index counts the RGBA the decoder gives.
    #[test]
    fn an_indexed_tiff_with_alpha_counts_as_rgba8() {
        let tiff = palette_tiff(8, true, &[0, 128]);
        let (decoded, _) = decode_image(Format::Tiff, &tiff, u64::MAX).unwrap();
        assert!(matches!(decoded, image::DynamicImage::ImageRgba8(_)));
        let layout = (decoded.width(), decoded.height(), decoded.as_bytes().len() as u64);
        assert!(matches!(sample_layout(&tiff, Format::Tiff), Some((inspected, Alpha::Rgba)) if inspected == layout));
    }

    /// A palette TIFF with 16-bit indices counts the 16-bit RGB the decoder gives.
    #[test]
    fn a_sixteen_bit_indexed_tiff_counts_as_rgb16() {
        let tiff = palette_tiff(16, false, &[0, 1]);
        let (decoded, _) = decode_image(Format::Tiff, &tiff, u64::MAX).unwrap();
        assert!(matches!(decoded, image::DynamicImage::ImageRgb16(_)));
        let layout = (decoded.width(), decoded.height(), decoded.as_bytes().len() as u64);
        assert_eq!(decoded_layout(&tiff, Format::Tiff), Some(layout));
    }

    /// The PNG fallback counts alpha when an RGB transparency chunk is present.
    #[test]
    fn a_png_header_fallback_counts_the_alpha_of_a_transparent_rgb() {
        let rgb = plain(Format::Png, ChannelLayout::Rgb, SampleType::U8);
        let keyed = with_png_transparency(&rgb, &[0, 71, 0, 71, 0, 71]);
        assert!(matches!(png_header_layout(&keyed), Some(((3, 2, 4), Alpha::Rgba))));
        assert!(matches!(png_header_layout(&keyed[..33]), Some(((3, 2, 3), Alpha::Other))));
    }

    /// A PNG cut off after its header counts what the whole file does.
    #[test]
    fn a_png_header_alone_says_what_drawing_a_pixel_takes() {
        for (channels, sample) in
            [(ChannelLayout::Rgba, SampleType::U8), (ChannelLayout::GrayA, SampleType::U16), (ChannelLayout::Gray, SampleType::U8)]
        {
            let file = plain(Format::Png, channels, sample);
            let held = |file| drawn_layout(file, Format::Png).map(|l| (l.samples, l.held));
            let whole = held(&file[..]);
            assert!(whole.is_some());
            assert_eq!(held(&file[..33]), whole, "{channels:?} {sample:?}");
        }
    }
}
