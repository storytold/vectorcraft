//! Images in the PDF: the document's images as the Compression settings say (resampled above a
//! resolution, compressed with ZIP or JPEG) and converted as the Output settings say
//! ([`Pixels`]), and pixels the writer makes itself (freeform gradients).
//!
//! Every image is classified as the settings are split: colour, greyscale (a grey colour type) or
//! monochrome (greyscale that is only black and white). An image already as asked (not resampled,
//! a JPEG kept as JPEG or another kept lossless) is embedded as it is; the others are decoded,
//! resampled and encoded again. JPEG needs opaque pixels: images with transparency stay lossless.
//! A gray or RGB image that carries a profile the Output settings convert from ([`ToSrgb`]) is
//! always decoded: its pixels are converted to sRGB and written without the profile, at 16 bits a
//! sample when it has them and is otherwise kept as it is; a JPEG kept as JPEG whose samples the
//! conversion leaves unchanged (an sRGB profile) keeps its JPEG data. A black-and-white image whose
//! converted levels are grey is compressed as greyscale. A colour image the Output settings also
//! convert to their destination ([`Pixels`]) goes from its profile to sRGB, then to the
//! destination, and so does one converted from its profile to an RGB destination whose untagged
//! images keep their numbers (Preserve Numbers); a grey one keeps its profile there, as grey
//! pixels are not converted.
//!
//! CMYK images ([`ImageBlob::cmyk`]) stay CMYK: a CMYK JPEG already as asked is embedded as it is
//! when its numbers are kept; the others' ink amounts are resampled, converted when the Output
//! settings convert CMYK colours ([`CmykPixels`]) and compressed again. CMYK JPEGs hold Adobe's
//! inverted samples, which the PDF writer's Decode array undoes. A CMYK image whose numbers are
//! kept carries the CMYK profile it is given ([`cmyk_icc`]), whether it is embedded as it is or
//! written again; without one it is untagged, a JPEG's own `ICC_PROFILE` segments included.
//! With Don't Include Profiles set ([`SourceProfiles::Remove`], [`CmykTag::Removed`]), a JPEG
//! embedded as it is loses its `ICC_PROFILE` segments, its other segments and compressed samples
//! unchanged.

use std::borrow::Cow;
use std::cell::Cell;
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use craft::pdf::write::backend as krilla;
use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageFormat, ImageReader};
use krilla::image::{BitsPerComponent, CustomImage, Image, ImageColorspace};

use vectorcraft_color::cms::{IccProfile, Intent, PROCESS_PLATES};
use vectorcraft_doc::ImageBlob;
use vectorcraft_doc::cmyk::{Inks, Patched, TooLarge, jpeg_components};
pub(crate) use vectorcraft_doc::cmyk::{MAX_ICC, valid_icc};
use vectorcraft_doc::resample::{Resample, premultiply, resized, unpremultiply};
use vectorcraft_doc::separated::{InkPlate, Separated};

use crate::output::{CmykPixels, Pixels};
use crate::{CompressionSettings, Downsample, ImageCodec, JpegQuality, MonoCodec};

/// Raw pixels: colour samples (RGB, grey or CMYK) and an optional alpha channel, of 8 bits a
/// sample or of 16 (big-endian), with the ICC profile the colour samples are in, if any.
#[derive(Clone, Hash)]
struct Raw {
    color: Arc<Vec<u8>>,
    alpha: Option<Arc<Vec<u8>>>,
    width: u32,
    height: u32,
    space: ImageColorspace,
    bits: BitsPerComponent,
    icc: Option<Arc<Vec<u8>>>,
}

impl CustomImage for Raw {
    fn color_channel(&self) -> &[u8] {
        &self.color
    }

    fn alpha_channel(&self) -> Option<&[u8]> {
        self.alpha.as_deref().map(Vec::as_slice)
    }

    fn bits_per_component(&self) -> BitsPerComponent {
        self.bits
    }

    fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn icc_profile(&self) -> Option<&[u8]> {
        self.icc.as_deref().map(Vec::as_slice)
    }

    fn color_space(&self) -> ImageColorspace {
        self.space
    }
}

/// `icc` when it is a well-formed profile ([`valid_icc`]) of the colour space `space` names: `GRAY`
/// for grey samples, `RGB ` for RGB ones. `None` for other profiles and spaces.
fn icc_for(icc: Option<Vec<u8>>, space: ImageColorspace) -> Option<Arc<Vec<u8>>> {
    let want = match space {
        ImageColorspace::Luma => *b"GRAY",
        ImageColorspace::Rgb => *b"RGB ",
        ImageColorspace::Cmyk | ImageColorspace::DeviceN => return None,
    };
    icc.filter(|icc| valid_icc(icc, want)).map(Arc::new)
}

/// The reader of image `bytes`, in the format they are in. A TIFF's reads the image the file is
/// shown as ([`vectorcraft_doc::cmyk::image_reader`]).
fn image_reader(bytes: &[u8]) -> image::ImageResult<ImageReader<Patched<'_>>> {
    let insufficient = || image::ImageError::Limits(image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory));
    vectorcraft_doc::cmyk::image_reader(bytes).ok_or_else(insufficient)
}

/// The ICC profile image `bytes` carries: a TIFF's tag 34675 (read by the TIFF decoder itself, up
/// to 16 MiB), another format's as its decoder reads it. `None` without one.
pub(crate) fn source_icc(bytes: &[u8]) -> Option<Vec<u8>> {
    let format = vectorcraft_doc::cmyk::image_format(bytes);
    #[cfg(test)]
    if format != Some(ImageFormat::Png) {
        TEST_RECODE_CONSTRUCTS.with(|count| count.set(count.get() + 1));
    }
    if format == Some(ImageFormat::Tiff) {
        #[cfg(test)]
        TEST_RECODE_PROFILE_READS.with(|count| count.set(count.get() + 1));
        return vectorcraft_doc::cmyk::tiff_icc_profile(bytes);
    }
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format?).into_decoder().ok()?;
    decoder.icc_profile().ok().flatten().filter(|icc| !icc.is_empty())
}

/// A `width` × `height` image of straight (not premultiplied) RGBA pixels, written as RGB (as
/// CMYK when `pixels` converts to CMYK), or as grey when every pixel is grey, except with
/// `keeps_rgb` ([`crate::output::ColorOut::keeps_neutral_rgb`]), with an alpha channel only when some
/// pixel isn't opaque. With an RGB `icc` profile, pixels that `pixels`
/// doesn't convert stay RGB and carry it; a grey one tags grey pixels. `interpolate` asks viewers
/// to smooth it when enlarged (PDF/A forbids it). `None` when `rgba` doesn't hold that many pixels.
fn from_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    interpolate: bool,
    pixels: Option<&Pixels>,
    icc: Option<Vec<u8>>,
    keeps_rgb: bool,
) -> Option<Image> {
    let px = rgba.as_chunks::<4>().0;
    if px.len() as u64 != width as u64 * height as u64 || px.is_empty() {
        return None;
    }
    let rgb_icc = pixels.is_none() && icc.as_deref().is_some_and(|icc| valid_icc(icc, *b"RGB "));
    let (color, space) = if !keeps_rgb && neutral(rgba) && !rgb_icc {
        (px.iter().map(|p| p[0]).collect(), ImageColorspace::Luma)
    } else if let Some(cmyk) = pixels.and_then(|p| p.cmyk(rgba)) {
        (cmyk, ImageColorspace::Cmyk)
    } else {
        (rgb_samples(px), ImageColorspace::Rgb)
    };
    let icc = icc_for(icc.filter(|_| pixels.is_none()), space);
    let alpha = px.iter().any(|p| p[3] < 255).then(|| Arc::new(px.iter().map(|p| p[3]).collect()));
    Image::from_custom(Raw { color: Arc::new(color), alpha, width, height, space, bits: BitsPerComponent::Eight, icc }, interpolate).ok()
}

/// The red, green and blue samples of RGBA `pixels`, allocated once at their final size.
fn rgb_samples(pixels: &[[u8; 4]]) -> Vec<u8> {
    let mut samples = Vec::with_capacity(pixels.len() * 3);
    samples.extend(pixels.iter().flat_map(|p| [p[0], p[1], p[2]]));
    samples
}

/// Decoded image `img` written losslessly as it is: grey or RGB samples (other kinds as RGB), with
/// an alpha channel only when some pixel isn't opaque, at 16 bits a sample when it has more than 8
/// and `sixteen_bit` allows it (PDF 1.5 and later), else at 8; tagged with ICC profile `icc` when
/// that is a profile of the samples' colour space (`GRAY` or `RGB `). `None` when it has no pixels.
pub(crate) fn from_decoded(img: DynamicImage, icc: Option<Vec<u8>>, interpolate: bool, sixteen_bit: bool) -> Option<Image> {
    let (width, height) = (img.width(), img.height());
    if width == 0 || height == 0 {
        return None;
    }
    let kind = img.color();
    let space = if kind.has_color() { ImageColorspace::Rgb } else { ImageColorspace::Luma };
    let n = if kind.has_color() { 3 } else { 1 };
    let deep = sixteen_bit && kind.bits_per_pixel() > 8 * u16::from(kind.channel_count());
    let (color, alpha, bits) = if deep {
        let s = if kind.has_color() { img.into_rgba16().into_raw() } else { img.into_luma_alpha16().into_raw() };
        let px = s.chunks_exact(n + 1);
        let mut color = Vec::with_capacity(px.len() * n * 2);
        color.extend(px.clone().flat_map(|p| p[..n].iter().flat_map(|v| v.to_be_bytes())));
        let alpha = (kind.has_alpha() && px.clone().any(|p| p[n] < u16::MAX)).then(|| {
            let mut samples = Vec::with_capacity(px.len() * 2);
            samples.extend(px.flat_map(|p| p[n].to_be_bytes()));
            samples
        });
        (color, alpha, BitsPerComponent::Sixteen)
    } else {
        let s = if kind.has_color() { img.into_rgba8().into_raw() } else { img.into_luma_alpha8().into_raw() };
        let px = s.chunks_exact(n + 1);
        let mut color = Vec::with_capacity(px.len() * n);
        color.extend(px.clone().flat_map(|p| p[..n].iter().copied()));
        let alpha = (kind.has_alpha() && px.clone().any(|p| p[n] < u8::MAX)).then(|| px.map(|p| p[n]).collect());
        (color, alpha, BitsPerComponent::Eight)
    };
    let raw = Raw { color: Arc::new(color), alpha: alpha.map(Arc::new), width, height, space, bits, icc: icc_for(icc, space) };
    Image::from_custom(raw, interpolate).ok()
}

/// [`decoded_image_or_refusal`] without the reason it gives no image.
#[cfg(test)]
pub(crate) fn decoded_image(bytes: &[u8], interpolate: bool, sixteen_bit: bool, profiles: SourceProfiles) -> Option<Image> {
    decoded_image_or_refusal(bytes, interpolate, sixteen_bit, profiles).ok()
}

/// Image `bytes` decoded and packed within the shared image budget, with its ICC profile when
/// `profiles` keeps it ([`SourceProfiles::Keep`]), as [`from_decoded`] writes it. `Err` with the
/// size its header declares when the budget refuses it ([`Recoded::budget_refused`]), and `Err`
/// with `None` when it can't be decoded.
pub(crate) fn decoded_image_or_refusal(
    bytes: &[u8],
    interpolate: bool,
    sixteen_bit: bool,
    profiles: SourceProfiles,
) -> Result<Image, Option<(u32, u32)>> {
    let header = recode_header(bytes).ok_or(None)?;
    let refused = Some(header.dims);
    let budget = ImageBudget::new(bytes);
    let (raster, codec) = header.reserve_decode(bytes, &budget).ok_or(refused)?;
    let decoded_bytes = raster.bytes;
    let codec_bytes = codec.bytes;
    let input = Raster {
        dims: header.dims,
        bpp: u64::from(header.color.bytes_per_pixel()),
        alpha: header.color.has_alpha(),
        gray: !header.color.has_color(),
        opaque: !header.color.has_alpha(),
    };
    let deep = sixteen_bit && header.color.bits_per_pixel() > 8 * u16::from(header.color.channel_count());
    // The profile is read before the pixels are packed, so the two scratch peaks never coexist.
    let icc = if profiles == SourceProfiles::Keep && header.profile {
        match recode_icc(bytes, codec_bytes, &budget) {
            Ok(icc) => icc,
            Err(image::ImageError::Limits(_)) => return Err(refused),
            Err(_) => return Err(None),
        }
    } else {
        None
    };
    let _profile = budget.reserve(icc.as_ref().map_or(0, |p| p.capacity() as u64 + p.len() as u64 * 2)).ok_or(refused)?;
    let output = native_peak(input, deep).ok_or(refused)?.saturating_sub(decoded_bytes + codec_bytes);
    let _output = budget.reserve(output).ok_or(refused)?;
    let codec_alloc = budget.remaining.get() + _output.bytes + codec.bytes;
    let img = reread_recode(bytes, decoded_bytes, codec_bytes, codec_alloc)
        .map_err(|e| matches!(e, image::ImageError::Limits(_)).then_some(header.dims))?;
    from_decoded(img, icc, interpolate, sixteen_bit).ok_or(None)
}

/// Are all of the RGBA pixels `rgba` grey?
fn neutral(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>().0.iter().all(|p| p[0] == p[1] && p[1] == p[2])
}

/// Colour `samples` (grey, RGB, or CMYK ink amounts, as `space` says) with an optional `alpha`
/// channel, written losslessly, tagged with ICC profile `icc` when given.
pub(crate) fn lossless(
    samples: Vec<u8>,
    alpha: Option<Arc<Vec<u8>>>,
    space: ImageColorspace,
    width: u32,
    height: u32,
    interpolate: bool,
    icc: Option<&[u8]>,
) -> Option<Image> {
    let icc = icc.map(|icc| Arc::new(icc.to_vec()));
    let raw = Raw { color: Arc::new(samples), alpha, width, height, space, bits: BitsPerComponent::Eight, icc };
    Image::from_custom(raw, interpolate).ok()
}

/// Most pixels an image is written with (134 million). The writer's decoders allocate what an
/// image's header declares, so [`recode`] writes an image that declares more scaled down to this
/// many ([`fit_size`]).
pub(crate) const MAX_EMBED_PIXELS: u64 = 1 << 27;

/// The memory budget of image `bytes` that [`recode`] decodes: what Open and Place decode it within
/// ([`vectorcraft_doc::raster_allowance`]), or its test value on this thread when that is less. The
/// decoded pixels, their conversions, the resampler's output and scratch and the samples written
/// are all held within it at once.
fn max_recode_bytes(bytes: &[u8]) -> u64 {
    #[cfg(test)]
    let most = TEST_RECODE_BYTES.get();
    #[cfg(not(test))]
    let most = u64::MAX;
    vectorcraft_doc::raster_allowance(bytes).min(most)
}

#[cfg(test)]
thread_local! {
    /// [`MAX_EMBED_PIXELS`] on this thread, lowered by tests that need an image past it.
    pub(crate) static TEST_MAX_EMBED_PIXELS: Cell<u64> = const { Cell::new(MAX_EMBED_PIXELS) };
    /// [`max_color_bytes`] on this thread, lowered by tests that need an image past it.
    pub(crate) static TEST_MAX_COLOR_BYTES: Cell<u64> = const { Cell::new(vectorcraft_doc::MAX_RASTER_ALLOC) };
    /// The memory budget left on this thread ([`max_recode_bytes`]), lowered by tests. Each
    /// [`ImageBudget`] starts from it and writes its balance back, so a reservation that is not
    /// released shows in the next image's budget.
    pub(crate) static TEST_RECODE_BYTES: Cell<u64> = const { Cell::new(vectorcraft_doc::MAX_RASTER_ALLOC) };
    /// TIFF profile payload extractions on this thread.
    pub(crate) static TEST_RECODE_PROFILE_READS: Cell<u64> = const { Cell::new(0) };
    /// Decoder constructions after the budget admits an image.
    pub(crate) static TEST_RECODE_CONSTRUCTS: Cell<u64> = const { Cell::new(0) };
    /// How many images [`recode`] has started decoding on this thread.
    pub(crate) static TEST_RECODE_DECODES: Cell<u64> = const { Cell::new(0) };
}

/// [`MAX_EMBED_PIXELS`], or its test value on this thread.
pub(crate) fn max_embed_pixels() -> u64 {
    #[cfg(test)]
    let max = TEST_MAX_EMBED_PIXELS.get();
    #[cfg(not(test))]
    let max = MAX_EMBED_PIXELS;
    max
}

/// The most bytes the samples of an image written in inks take
/// ([`vectorcraft_doc::MAX_RASTER_ALLOC`]), or its test value on this thread.
pub(crate) fn max_color_bytes() -> u64 {
    #[cfg(test)]
    let max = TEST_MAX_COLOR_BYTES.get();
    #[cfg(not(test))]
    let max = vectorcraft_doc::MAX_RASTER_ALLOC;
    max
}

/// Proportional dimensions within the pixel limit. Images already within it keep their size;
/// fitted sides have at least one pixel and do not exceed JPEG's side limit.
pub(crate) fn fit_size((w, h): (u32, u32), max: u64) -> (u32, u32) {
    let pixels = u64::from(w) * u64::from(h);
    if pixels <= max {
        return (w, h);
    }
    let scale = (max as f64 / pixels as f64).sqrt().min(f64::from(u16::MAX) / f64::from(w.max(h)));
    let side = |n: u32| ((f64::from(n) * scale).floor() as u32).clamp(1, n);
    let (mut nw, mut nh) = (side(w), side(h));
    // Holding the shorter side at one pixel can leave the longer side above the limit.
    if u64::from(nw) * u64::from(nh) > max {
        let cut = |long: u32, short: u32| u32::try_from(max / u64::from(short)).unwrap_or(long).clamp(1, long);
        if nw >= nh {
            nw = cut(nw, nh);
        } else {
            nh = cut(nh, nw);
        }
    }
    (nw, nh)
}

/// The bytes of `w` × `h` pixels of `bytes_per_pixel` bytes each; `None` when that overflows.
pub(crate) fn raster_bytes((w, h): (u32, u32), bytes_per_pixel: u64) -> Option<u64> {
    (u64::from(w) * u64::from(h)).checked_mul(bytes_per_pixel)
}

/// The memory budget of one image [`recode`] decodes: [`max_recode_bytes`], from which each
/// allocation it covers is reserved before it is made.
struct ImageBudget {
    /// The bytes not reserved.
    remaining: Cell<u64>,
}

impl ImageBudget {
    /// The budget of image `bytes` ([`max_recode_bytes`]).
    fn new(bytes: &[u8]) -> Self {
        Self { remaining: Cell::new(max_recode_bytes(bytes)) }
    }

    /// `bytes` reserved until the reservation is dropped; `None`, with nothing reserved, when
    /// fewer are left.
    fn reserve(&self, bytes: u64) -> Option<Reservation<'_>> {
        self.remaining.set(self.remaining.get().checked_sub(bytes)?);
        Some(Reservation { balance: &self.remaining, bytes })
    }
}

#[cfg(test)]
impl Drop for ImageBudget {
    fn drop(&mut self) {
        TEST_RECODE_BYTES.set(self.remaining.get());
    }
}

/// Bytes reserved from an [`ImageBudget`], given back when dropped.
struct Reservation<'a> {
    /// The budget's balance.
    balance: &'a Cell<u64>,
    /// The bytes reserved.
    bytes: u64,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.balance.set(self.balance.get() + self.bytes);
    }
}

/// The peak bytes besides the input when resampling `from` pixels of `bpp` bytes to `to` with
/// `how`: output, scratch and any conversion. `clear` means pixels may be nonopaque; `rgba8`
/// means their buffer moves into filtered resampling. Other clear inputs are dropped after
/// conversion, before resize scratch is allocated. Opaque pixels keep their sample format.
/// `None` when the estimate overflows.
fn resize_bytes(from: (u32, u32), to: (u32, u32), bpp: u64, clear: bool, rgba8: bool, how: Resample) -> Option<u64> {
    if from == to {
        return Some(0);
    }
    let weighted = clear && how != Resample::Filter(FilterType::Nearest);
    let output = raster_bytes(to, if weighted { 4 } else { bpp })?;
    match how {
        Resample::Average if clear => {
            // A cropped source row and its RGBA copy, plus five f64 sums per output column.
            output.checked_add(u64::from(from.0) * (bpp + 4))?.checked_add(u64::from(to.0) * 40)
        }
        Resample::Average => Some(output),
        Resample::Filter(filter) => {
            // The vertical pass holds RGBA floats at source width and destination height.
            // Each pass grows one vector of f32 weights, with at most one weight per input
            // sample along its axis. Allow for capacity growth and the old allocation.
            let weights = 12 * u64::from(from.0.max(from.1).max(4));
            let resizing = output.checked_add(raster_bytes((from.0, to.1), 16)?)?.checked_add(weights)?;
            if clear && filter != FilterType::Nearest && !rgba8 {
                let copy = raster_bytes(from, 4)?;
                Some(copy.max(copy.checked_add(resizing)?.saturating_sub(raster_bytes(from, bpp)?)))
            } else {
                Some(resizing)
            }
        }
    }
}

/// `img` scaled down to `w` × `h` pixels to fit [`MAX_EMBED_PIXELS`], each new pixel the mean of
/// the old ones it covers ([`Resample::Average`]). A `gray` image stays gray, with its alpha.
fn fitted(img: DynamicImage, (w, h): (u32, u32), gray: bool) -> DynamicImage {
    match resized(img, w, h, Resample::Average) {
        // Averaged with clear pixels, a gray image comes back as RGBA whose red, green and blue
        // are the same gray: kept as that gray and alpha, so a GRAY profile still converts it.
        DynamicImage::ImageRgba8(rgba) if gray => {
            let mut samples = Vec::with_capacity(rgba.as_raw().len() / 2);
            samples.extend(rgba.as_raw().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[3]]));
            image::GrayAlphaImage::from_raw(w, h, samples).map_or(DynamicImage::ImageRgba8(rgba), DynamicImage::ImageLumaA8)
        }
        other => other,
    }
}

/// The CMYK ICC profile image `blob` carries ([`ImageBlob::cmyk_icc_profile`]), when it is one a
/// CMYK image can be tagged with ([`valid_icc`]). `None` for other images and other profiles.
pub(crate) fn cmyk_icc(blob: &ImageBlob) -> Option<Vec<u8>> {
    blob.cmyk_icc_profile().filter(|icc| valid_icc(icc, *b"CMYK"))
}

/// Whether the image declares an ICC profile, even if its bytes cannot tag the CMYK samples.
pub(crate) fn declares_icc(blob: &ImageBlob) -> bool {
    if blob.bytes.starts_with(&[0xff, 0xd8]) { jpeg_has_icc(&blob.bytes) } else { vectorcraft_doc::cmyk::tiff_has_icc_tag(&blob.bytes) }
}

/// [`from_rgba`] of pixels converted by `pixels` (when given).
pub(crate) fn from_rgba_in(mut rgba: Vec<u8>, width: u32, height: u32, interpolate: bool, pixels: Option<&Pixels>, keeps_rgb: bool) -> Option<Image> {
    if let Some(p) = pixels {
        p.rgb_in_place(&mut rgba);
    }
    from_rgba(&rgba, width, height, interpolate, pixels, None, keeps_rgb)
}

/// A `width` × `height` image of CMYK ink amounts `inks` (four bytes a pixel), converted by
/// `convert` (when given), with straight `alpha` (one byte a pixel) carried only when some pixel
/// isn't opaque. `None` when the buffers don't hold that many pixels.
pub(crate) fn from_inks(inks: Vec<u8>, alpha: Vec<u8>, width: u32, height: u32, interpolate: bool, convert: Option<&CmykPixels>) -> Option<Image> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || inks.len() as u64 != pixels * 4 || alpha.len() as u64 != pixels {
        return None;
    }
    let alpha = alpha.iter().any(|a| *a < 255).then_some(alpha);
    let (samples, space) = match convert {
        Some(p) => p.convert(&inks),
        None => (inks, ImageColorspace::Cmyk),
    };
    lossless(samples, alpha.map(Arc::new), space, width, height, interpolate, None)
}

/// The kinds of images the Compression section has settings for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Color,
    Gray,
    Mono,
}

/// How an image's pixels are compressed in the file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Codec {
    /// JPEG images stay JPEG (at this quality when they are resampled); the others are lossless.
    Auto(u8),
    Zip,
    Jpeg(u8),
}

/// The settings for one kind of image.
struct Rule {
    downsample: Downsample,
    /// Target resolution, and the resolution above which images are resampled (ppi).
    ppi: f64,
    above: f64,
    codec: Codec,
    /// Why the codec differs from the one asked for (that one isn't available).
    instead: Option<&'static str>,
}

const UNCOMPRESSED: &str = "uncompressed images are not written: images are compressed with ZIP";
const CMYK_KEPT: &str = "a CMYK image couldn't be decoded: it is written as it is, not resampled or converted";
const CMYK_RGB: &str = "a CMYK image couldn't be decoded in CMYK: it is written in RGB";
/// [`CMYK_KEPT`] and [`CMYK_RGB`] when the cause is [`TooLarge`].
pub(crate) const CMYK_KEPT_NO_MEMORY: &str =
    "there isn't enough memory for the inks of a CMYK image: it is written as it is, not resampled or converted";
pub(crate) const CMYK_RGB_NO_MEMORY: &str = "there isn't enough memory for the inks of a CMYK image: it is written in RGB";
/// The note for a CMYK image with a color mask and an opacity mask, whose shown RGB pixels go through
/// the Output settings when the cause is [`TooLarge`].
pub(crate) const CMYK_SHOWN_NO_MEMORY: &str =
    "there isn't enough memory for the inks of a CMYK image with a color mask: the RGB pixels it shows are used instead";
pub(crate) const JPEG_TO_ZIP: &str =
    "an image was compressed with ZIP instead of JPEG because its color profile metadata could not be removed from the JPEG data";

/// JPEG quality (1–100) of a quality setting.
fn quality(q: JpegQuality) -> u8 {
    match q {
        JpegQuality::Minimum => 10,
        JpegQuality::Low => 30,
        JpegQuality::Medium => 55,
        JpegQuality::High => 80,
        JpegQuality::Maximum => 95,
    }
}

fn rule(c: &CompressionSettings, kind: Kind) -> Rule {
    if kind == Kind::Mono {
        let m = &c.mono;
        let instead = match m.compression {
            MonoCodec::Zip => None,
            MonoCodec::None => Some(UNCOMPRESSED),
            MonoCodec::CcittG3 | MonoCodec::CcittG4 => Some("CCITT compression is not supported: monochrome images are compressed with ZIP"),
            MonoCodec::RunLength => Some("Run Length compression is not supported: monochrome images are compressed with ZIP"),
        };
        return Rule { downsample: m.downsample, ppi: m.ppi, above: m.above_ppi, codec: Codec::Zip, instead };
    }
    let i = if kind == Kind::Color { &c.color } else { &c.gray };
    let (codec, instead) = match i.compression {
        ImageCodec::Auto => (Codec::Auto(quality(i.quality)), None),
        ImageCodec::Zip => (Codec::Zip, None),
        ImageCodec::Jpeg => (Codec::Jpeg(quality(i.quality)), None),
        ImageCodec::None => (Codec::Zip, Some(UNCOMPRESSED)),
        ImageCodec::Jpeg2000 => (Codec::Zip, Some("JPEG 2000 compression is not supported: those images are compressed with ZIP")),
    };
    Rule { downsample: i.downsample, ppi: i.ppi, above: i.above_ppi, codec, instead }
}

/// The dimensions and row-by-row samples of a written soft mask, when available for seam checks.
pub(crate) type WrittenAlpha = Option<(u32, u32, Arc<Vec<u8>>)>;

/// What [`recode`] makes of an image.
#[derive(Default)]
pub(crate) struct Recoded {
    /// The image to write. `None` permits a retry with the source image and its fallback profile
    /// policy, unless it was refused by the budget, too large, or left unconverted.
    pub image: Option<Image>,
    /// The soft mask written by [`recode_cmyk`] when the image has one.
    pub written_alpha: WrittenAlpha,
    /// Set when the image isn't compressed as asked.
    pub warning: Option<&'static str>,
    /// A note on the source profile: it cannot be read or used, or lacks a table the conversion needs.
    pub note: Option<Cow<'static, str>>,
    /// An override for the source profile policy if the exporter retries with the original image.
    pub fallback_profiles: Option<SourceProfiles>,
    /// Set when the colors were to be converted but the image couldn't be decoded within the
    /// budget or written with them: the source image, kept as it is, would be in its own colors.
    /// [`Self::budget_refused`] takes precedence in the export's warnings.
    pub unconverted: bool,
    /// Set when there wasn't enough memory for the inks of a CMYK image that is then left out
    /// ([`Self::unconverted`]) or written in RGB; not for a JPEG kept as it is, in its inks.
    pub no_memory: bool,
    /// The source size (pixels) when the memory budget ([`max_recode_bytes`]) or a decoder's
    /// allocation limit refused the image, or its compressed JPEG data ran out of room.
    pub budget_refused: Option<(u32, u32)>,
    /// The source size (pixels) when it is more than are written ([`MAX_EMBED_PIXELS`]).
    pub oversize: Option<(u32, u32)>,
}

/// How [`recode`] converts a gray or RGB image that carries an ICC profile to sRGB
/// ([`crate::output::ColorOut::image_srgb_intent`]): the destination when it is sRGB, else the
/// step before the image's [`Pixels`] conversion.
#[derive(Clone, Copy)]
pub(crate) struct ToSrgb<'a> {
    /// The rendering intent of the conversion.
    pub intent: Intent,
    /// 16-bit samples may be written (PDF 1.5 and later).
    pub sixteen_bit: bool,
    /// The colour output whose [`crate::output::ColorOut::tagged_pixels`] then convert a colour
    /// image converted from its profile, when other colour images are not converted (`recode`'s
    /// `convert`): to an RGB destination whose untagged images keep their numbers (Preserve
    /// Numbers). Its table is built when the first such image needs it.
    pub then: Option<&'a crate::output::ColorOut>,
    /// Gray images are converted too: with an sRGB destination
    /// ([`crate::output::ColorOut::converts_grey_images`]). In the others they keep their profile.
    pub grey: bool,
}

/// The profile policy and sample depth supported by the PDF being written.
pub(crate) struct ImageOutput<'a> {
    pub profiles: SourceProfiles,
    pub to_srgb: Option<ToSrgb<'a>>,
    pub sixteen_bit: bool,
    /// Color images whose pixels are all grey stay RGB ([`crate::output::ColorOut::keeps_neutral_rgb`]).
    pub keeps_rgb: bool,
}

/// What happens to the ICC profile a gray or RGB image carries
/// ([`crate::output::ColorOut::source_profiles`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceProfiles {
    /// The image keeps a well-formed gray or RGB profile ([`valid_icc`]).
    Keep,
    /// The image is untagged; a JPEG embedded as it is keeps its data unchanged (PDF/X-1a).
    Untag,
    /// The image is untagged and a JPEG embedded as it is loses its `ICC_PROFILE` segments, its
    /// other segments and compressed samples unchanged (Don't Include Profiles).
    Remove,
}

/// The CMYK profile [`recode_cmyk`] tags a CMYK image that keeps its numbers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CmykTag<'a> {
    /// This profile ([`cmyk_icc`]).
    Profile(&'a [u8]),
    /// None; a JPEG embedded as it is keeps its data unchanged.
    Untagged,
    /// None, and a JPEG embedded as it is loses its `ICC_PROFILE` segments, its other segments
    /// and compressed samples unchanged.
    Removed,
}

impl<'a> CmykTag<'a> {
    /// The profile the image is tagged with.
    fn icc(self) -> Option<&'a [u8]> {
        match self {
            Self::Profile(icc) => Some(icc),
            Self::Untagged | Self::Removed => None,
        }
    }
}

/// JPEG `bytes` as they are embedded: without their `ICC_PROFILE` segments with `remove`
/// ([`vectorcraft_doc::cmyk::jpeg_without_icc`]), otherwise `bytes` itself, shared. `None` when the
/// segments can't be taken out.
pub(crate) fn jpeg_data(bytes: &Arc<Vec<u8>>, remove: bool) -> Option<Arc<Vec<u8>>> {
    if remove && jpeg_has_icc(bytes) {
        // The shared rewriter only strips header metadata. Use decoded pixels if an ICC
        // segment between scans remains.
        vectorcraft_doc::cmyk::jpeg_without_icc(bytes).filter(|data| !jpeg_has_icc(data)).map(Arc::new)
    } else {
        Some(bytes.clone())
    }
}

/// The ICC profile image `bytes` carries ([`source_icc`]), when it is a well-formed profile of
/// colour space `space` (`GRAY` or `RGB `, [`valid_icc`]): `None` without one, `Some(None)` when
/// the CMS can't read it.
fn source_profile(icc: Option<&[u8]>, space: [u8; 4]) -> Option<Option<IccProfile>> {
    let icc = icc.filter(|icc| valid_icc(icc, space))?;
    Some(IccProfile::from_bytes(None, icc).ok())
}

const UNCONVERTED: &str = "an image's ICC profile couldn't be used: the image is not converted to sRGB";
const CONVERTED_AS_SRGB: &str = "an image's ICC profile couldn't be used: its colors are converted to the destination as sRGB";

const UNDECODED: &str = "an image couldn't be decoded and is not converted to sRGB";

/// `img` converted from ICC profile `p` to sRGB with `intent`: at 16 bits a sample when it has
/// more than 8, else at 8, with its alpha; and whether any sample changed. A grey image stays grey, each level as the sRGB grey it converts to. `None` when the
/// pixels can't be converted.
fn into_srgb(img: DynamicImage, p: &IccProfile, intent: Intent) -> Option<(DynamicImage, bool)> {
    let kind = img.color();
    let deep = kind.bits_per_pixel() > 8 * u16::from(kind.channel_count());
    let to8 = |v: f32| v.round() as u8;
    let to16 = |v: f32| v.round() as u16;
    Some(match (kind.has_color(), deep) {
        (true, true) => {
            let mut s = img.into_rgba16();
            let changed = convert_samples(&mut s, 3, p, intent, 65_535.0, to16)?;
            (DynamicImage::ImageRgba16(s), changed)
        }
        (true, false) => {
            let mut s = img.into_rgba8();
            let changed = convert_samples(&mut s, 3, p, intent, 255.0, to8)?;
            (DynamicImage::ImageRgba8(s), changed)
        }
        (false, true) => {
            let mut s = img.into_luma_alpha16();
            let changed = convert_samples(&mut s, 1, p, intent, 65_535.0, to16)?;
            (DynamicImage::ImageLumaA16(s), changed)
        }
        (false, false) => {
            let mut s = img.into_luma_alpha8();
            let changed = convert_samples(&mut s, 1, p, intent, 255.0, to8)?;
            (DynamicImage::ImageLumaA8(s), changed)
        }
    })
}

/// Pixels [`convert_samples`] converts at a time.
const ICC_RUN: usize = 4096;

/// Convert the `n` colour samples (1: grey, 3: RGB) of each pixel of `samples` (followed by an
/// alpha sample each, which is left as it is) from ICC profile `p` to sRGB with `intent`, a run of
/// pixels at a time; `max` is a sample's largest value, `back` turns a value of 0 to `max` into a
/// sample. Grey pixels take the mean of the sRGB values. Whether any sample changed; `None` when
/// the transform fails.
fn convert_samples<T: Copy + PartialEq + Into<f32>>(
    samples: &mut [T],
    n: usize,
    p: &IccProfile,
    intent: Intent,
    max: f32,
    back: impl Fn(f32) -> T,
) -> Option<bool> {
    let mut src = Vec::with_capacity(ICC_RUN * n);
    let mut dst = vec![0.0f32; ICC_RUN * 3];
    let mut changed = false;
    for run in samples.chunks_mut(ICC_RUN * (n + 1)) {
        src.clear();
        src.extend(run.chunks_exact(n + 1).flat_map(|px| px.iter().take(n).map(|v| (*v).into() / max)));
        let out = dst.get_mut(..src.len() / n * 3)?;
        p.to_srgb_pixels(&src, out, intent)?;
        for (px, rgb) in run.chunks_exact_mut(n + 1).zip(out.as_chunks::<3>().0) {
            let grey = [rgb.iter().sum::<f32>() / 3.0];
            let values: &[f32] = if n == 1 { &grey } else { rgb };
            for (v, c) in px.iter_mut().zip(values) {
                let new = back(c * max);
                changed |= new != *v;
                *v = new;
            }
        }
    }
    Some(changed)
}

/// Is `img` (a grey image) only black and white?
fn bilevel(img: &DynamicImage) -> bool {
    img.to_luma_alpha8().pixels().all(|p| p[0] == 0 || p[0] == 255)
}

/// The size `r` gives an image of `w` × `h` pixels placed `size` points wide and high: a side
/// whose resolution is above the threshold goes down to the target resolution.
fn sized(r: &Rule, (w, h): (u32, u32), size: (f64, f64)) -> (u32, u32) {
    let ppi = |px: u32, pt: f64| px as f64 * 72.0 / pt.abs();
    let (px, py) = (ppi(w, size.0), ppi(h, size.1));
    let resample = r.downsample != Downsample::None && [px, py].iter().any(|p| p.is_finite() && *p > r.above);
    let side = |n: u32, p: f64| if resample && p.is_finite() && p > r.ppi { ((n as f64 * r.ppi / p).round() as u32).clamp(1, n) } else { n };
    (side(w, px), side(h, py))
}

/// Is an image of `dims` pixels placed `size` points already as `r` asks: not resampled, and
/// lossless or (`jpeg`) a JPEG kept as JPEG?
fn kept(r: &Rule, dims: (u32, u32), size: (f64, f64), jpeg: bool) -> bool {
    sized(r, dims, size) == dims
        && match r.codec {
            Codec::Auto(_) => true,
            Codec::Zip => !jpeg,
            Codec::Jpeg(_) => jpeg,
        }
}

/// The JPEG quality `r` compresses an image with (`jpeg`: it is a JPEG); `None`: lossless.
fn jpeg_quality(r: &Rule, jpeg: bool) -> Option<u8> {
    match r.codec {
        Codec::Jpeg(q) => Some(q),
        Codec::Auto(q) if jpeg => Some(q),
        _ => None,
    }
}

/// How `r` resamples an image.
fn resampling(r: &Rule) -> Resample {
    match r.downsample {
        Downsample::Average => Resample::Average,
        Downsample::Subsample => Resample::Filter(FilterType::Nearest),
        Downsample::Bicubic | Downsample::None => Resample::Filter(FilterType::CatmullRom),
    }
}

/// `img` resampled to `w` × `h` pixels as `r` says, the colors of an image with alpha weighted by
/// it ([`resized`]).
fn resample(img: DynamicImage, r: &Rule, (w, h): (u32, u32)) -> DynamicImage {
    resized(img, w, h, resampling(r))
}

/// The four channels of `img` resampled to `w` × `h` pixels as `r` says, each on its own.
fn resample_channels(img: DynamicImage, r: &Rule, (w, h): (u32, u32)) -> DynamicImage {
    if (w, h) == (img.width(), img.height()) {
        return img;
    }
    match resampling(r) {
        Resample::Average => img.thumbnail_exact(w, h),
        Resample::Filter(f) => img.resize_exact(w, h, f),
    }
}

/// Does the image in `bytes` hold grey samples, which [`recode`] keeps grey whatever the Output
/// settings? Reads only its header; `false` for one that can't be read.
pub(crate) fn is_grey(bytes: &[u8]) -> bool {
    recode_header(bytes).is_some_and(|h| !h.color.has_color())
}

/// Does the image in `bytes` hold samples without alpha, as every JPEG does? Reads only its header;
/// `false` for one that can't be read.
pub(crate) fn is_alpha_free(bytes: &[u8]) -> bool {
    recode_header(bytes).is_some_and(|h| !h.color.has_alpha())
}

/// Does image `blob` hold see-through pixels, at the depth [`from_decoded`] writes its alpha in?
/// For recognized headers with alpha, decode within the PDF image budget and release the raster.
pub(crate) fn is_see_through(blob: &ImageBlob, sixteen_bit: bool) -> bool {
    if let Some(header) = recode_header(&blob.bytes) {
        let color = header.color;
        if !color.has_alpha() {
            return false;
        }
        let budget = ImageBudget::new(&blob.bytes);
        let Some((raster, codec)) = header.reserve_decode(&blob.bytes, &budget) else { return false };
        let codec_alloc = budget.remaining.get() + codec.bytes;
        let Ok(img) = reread_recode(&blob.bytes, raster.bytes, codec.bytes, codec_alloc) else { return false };
        drop(codec);
        return match img {
            DynamicImage::ImageLumaA8(pixels) => pixels.pixels().any(|p| p.0[1] < u8::MAX),
            DynamicImage::ImageRgba8(pixels) => pixels.pixels().any(|p| p.0[3] < u8::MAX),
            DynamicImage::ImageLumaA16(pixels) if sixteen_bit => pixels.pixels().any(|p| p.0[1] < u16::MAX),
            DynamicImage::ImageRgba16(pixels) if sixteen_bit => pixels.pixels().any(|p| p.0[3] < u16::MAX),
            other if !other.color().has_alpha() => false,
            other => {
                let color = other.color().has_color();
                let bpp = (if color { 4 } else { 2 }) * (if sixteen_bit { 2 } else { 1 });
                let Some(copy) = raster_bytes((other.width(), other.height()), bpp) else { return false };
                let Some(_copy) = budget.reserve(copy) else { return false };
                match (sixteen_bit, color) {
                    (true, true) => other.into_rgba16().pixels().any(|p| p.0[3] < u16::MAX),
                    (true, false) => other.into_luma_alpha16().pixels().any(|p| p.0[1] < u16::MAX),
                    (false, true) => other.into_rgba8().pixels().any(|p| p.0[3] < u8::MAX),
                    (false, false) => other.into_luma_alpha8().pixels().any(|p| p.0[1] < u8::MAX),
                }
            }
        };
    }
    blob.has_transparency()
}

/// The size and decoded sample layout used to plan recoding before any pixels are read.
#[derive(Clone, Copy)]
struct Raster {
    /// Width and height in pixels.
    dims: (u32, u32),
    /// Bytes a pixel.
    bpp: u64,
    /// The pixels carry alpha.
    alpha: bool,
    /// The source uses gray samples.
    gray: bool,
    /// The pixels are known to be opaque; conversion and fitting preserve that property.
    opaque: bool,
}

impl Raster {
    /// The bytes of its pixels; `None` when that overflows.
    fn bytes(self) -> Option<u64> {
        raster_bytes(self.dims, self.bpp)
    }

    /// Peak bytes besides these pixels when resampled to `to` with `how`, preserving known opacity.
    fn resize_bytes(self, to: (u32, u32), how: Resample) -> Option<u64> {
        resize_bytes(self.dims, to, self.bpp, self.alpha && !self.opaque, self.alpha && !self.gray && self.bpp == 4, how)
    }
}

/// The bytes writing `dims` pixels holds: RGBA, one gray or three RGB samples (CMYK with
/// `cmyk`), and alpha only when the source can have it. The CMYK flat-map collection can hold its old and new allocations
/// together while growing (up to three times its sample length, or 8 bytes).
fn encode_bytes(dims: (u32, u32), cmyk: bool, gray: bool, alpha: bool) -> Option<u64> {
    if cmyk {
        raster_bytes(dims, 5)?.checked_add(raster_bytes(dims, 12)?.max(8))
    } else {
        raster_bytes(dims, 4 + if gray { 1 } else { 3 } + u64::from(alpha))
    }
}

/// The most bytes held at once while `input` is resampled and written as `rule` says (placed
/// `size` points, converted by `convert`; `tagged`: its profile conversion and output policy; `oversize`:
/// scaled down to fit), the input included. `None` when that overflows.
fn recode_peak(
    input: Raster,
    rule: &Rule,
    size: (f64, f64),
    jpeg: bool,
    convert: Option<&Pixels>,
    tagged: Option<ToSrgb>,
    oversize: bool,
) -> Option<u64> {
    let target = sized(rule, input.dims, size);
    let keep = !oversize && kept(rule, input.dims, size, jpeg) && convert.is_none();
    let samples = input.bytes()?;
    if keep && tagged.is_none() {
        return Some(samples);
    }
    // The unchanged lossless profile route returns native samples before RGBA encoding.
    if keep
        && jpeg_quality(rule, jpeg).is_none()
        && let Some(tagged) = tagged.filter(|t| t.then.is_none())
    {
        let deep = tagged.sixteen_bit && input.bpp > if input.gray { 2 } else { 4 };
        return native_peak(input, deep);
    }
    let resized = samples.checked_add(input.resize_bytes(target, resampling(rule))?)?;
    // Once resized, only the result, its possible RGBA copy, and the writer's samples remain.
    // Matching RGBA8 buffers move into encoding without another copy.
    let rgba_copy = if input.bpp == 4 && input.alpha && !input.gray { 0 } else { input.bpp };
    let rgba = raster_bytes(target, rgba_copy + 4)?;
    let encoded = rgba.max(encode_bytes(target, matches!(convert, Some(Pixels::Cmyk(_))), input.gray, !input.opaque)?);
    Some(resized.max(encoded))
}

/// Native packing may create a gray-alpha or RGBA buffer, then separate color and alpha
/// samples. Matching inputs move without a copy, and opaque sources need no alpha samples.
/// New capacities are allocated once at their final sizes in [`from_decoded`].
fn native_peak(input: Raster, deep: bool) -> Option<u64> {
    let channels = if input.gray { 1 } else { 3 };
    let depth = if deep { 2 } else { 1 };
    let packed = (channels + 1) * depth;
    // Matching gray-alpha and RGBA buffers are moved by into_luma_alpha* / into_rgba*.
    let copy = if input.alpha && input.bpp == packed { 0 } else { input.bpp };
    let bpp = (copy + packed).max(packed + (channels + u64::from(!input.opaque)) * depth);
    raster_bytes(input.dims, bpp)?.checked_add(32)
}

/// The peak through classification and fitting, and the raster layout handed to the settings.
fn fit_peak(input: Raster, dims: (u32, u32), gray: bool) -> Option<(u64, Raster)> {
    let decoded = input.bytes()?;
    let classified = decoded.checked_add(if gray { raster_bytes(input.dims, 2)? } else { 0 })?;
    if input.dims == dims {
        return Some((classified, input));
    }
    let resized = decoded.checked_add(input.resize_bytes(dims, Resample::Average)?)?;
    // After resizing a gray image with alpha, the RGBA result and gray-alpha copy can coexist.
    let gray_copy = if gray && input.alpha { raster_bytes(dims, 6)? } else { 0 };
    let min_bpp = match (input.alpha, gray) {
        (true, true) => 2,
        (true, false) => 4,
        _ => 0,
    };
    let fitted = Raster { dims, bpp: input.bpp.max(min_bpp), alpha: input.alpha, gray, opaque: input.opaque };
    Some((classified.max(resized).max(gray_copy), fitted))
}

/// The peak while `input` is converted from its ICC profile, and the converted sample layout.
/// `deep` keeps more than 8 bits a sample. [`into_srgb`] converts gray-alpha and RGBA pixels of
/// the output's depth in their own buffer; other layouts are copied into a new one first. Only
/// originally monochrome levels (`mono`) need a second classification copy to decide whether the
/// converted levels are gray.
fn profile_peak(input: Raster, mono: bool, deep: bool) -> Option<(u64, Raster)> {
    let channels = if input.gray { 2 } else { 4 };
    let packed = channels * if deep { 2 } else { 1 };
    let output = Raster { bpp: input.bpp.max(packed), alpha: true, ..input };
    let samples = output.bytes()?;
    let floats = (ICC_RUN * 6 * size_of::<f32>()) as u64;
    let copied = if input.alpha && input.bpp == packed { 0 } else { input.bytes()? };
    let converting = copied.checked_add(samples)?.checked_add(floats)?;
    let classified = samples.checked_add(if mono { raster_bytes(input.dims, 2)? } else { 0 })?;
    Some((converting.max(classified), output))
}

/// `keep` for image `bytes` whose decoder can't be made within its budget: refused by
/// the budget ([`Recoded::budget_refused`]) when the size its header declares is beyond it,
/// [`Recoded::oversize`] when that size is beyond [`MAX_EMBED_PIXELS`].
fn unreadable_header(bytes: &[u8], keep: Recoded) -> Recoded {
    let layout = craft_image_codecs::detect(bytes).and_then(|format| vectorcraft_doc::decode::decoded_layout(bytes, format));
    let Some((w, h, bpp)) = layout else { return keep };
    let dims = (w, h);
    if raster_bytes(dims, bpp).is_none_or(|n| n > vectorcraft_doc::raster_allowance(bytes)) {
        return Recoded { budget_refused: Some(dims), ..keep };
    }
    let oversize = (u64::from(w) * u64::from(h) > max_embed_pixels()).then_some(dims);
    Recoded { oversize, ..keep }
}

/// Header facts obtained without constructing a PNG, JPEG or GIF decoder.
struct RecodeHeader {
    dims: (u32, u32),
    color: image::ColorType,
    profile: bool,
}

impl RecodeHeader {
    /// Reserve the decoded raster and the decoder's own storage before reading the pixels.
    fn reserve_decode<'a>(&self, bytes: &[u8], budget: &'a ImageBudget) -> Option<(Reservation<'a>, Reservation<'a>)> {
        let decoded_bytes = raster_bytes(self.dims, u64::from(self.color.bytes_per_pixel()))?;
        let codec_bytes = self.codec_bytes(bytes)?;
        Some((budget.reserve(decoded_bytes)?, budget.reserve(codec_bytes)?))
    }

    /// Decoder storage in addition to the destination raster. PNG filtering retains rows and
    /// a growing inflate window; allow old and new capacities plus fixed inflate scratch. A PNG
    /// decoder also buffers and copies its text, EXIF and compressed profile chunks, and a GIF
    /// decoder its profile and XMP extensions. [`jpeg_decoder_bytes`] and [`webp_decoder_bytes`]
    /// count the others' storage. TIFF JPEG chunks are charged separately; only their decoded
    /// storage bypasses the decoder's limits.
    fn codec_bytes(&self, bytes: &[u8]) -> Option<u64> {
        if bytes.starts_with(b"\x89PNG") {
            let row = u64::from(self.dims.0).checked_mul(u64::from(self.color.bytes_per_pixel()))?.checked_add(1)?;
            // One doubling buffer takes each chunk, with its old allocation live, before the CRC
            // is checked. Text and EXIF are then copied, text at up to two bytes a character.
            let (mut longest, mut copied) = (0, 0);
            for (kind, data, _) in png_raw_chunks(bytes) {
                let len = data.len() as u64;
                if [b"tEXt", b"zTXt", b"iTXt", b"eXIf"].iter().any(|k| kind == *k) {
                    copied += len;
                } else if kind != b"iCCP" {
                    continue;
                }
                longest = len.max(longest);
            }
            row.checked_mul(24)?.checked_add(512 << 10)?.checked_add(longest * 3 + copied * 2)
        } else if bytes.starts_with(&[0xff, 0xd8]) {
            jpeg_decoder_bytes(bytes, self.dims, self.color.channel_count())
        } else if is_gif(bytes) {
            // Each is put together in a doubling buffer, with the old allocation live.
            gif_extension_bytes(bytes, GIF_ICC).checked_add(gif_extension_bytes(bytes, b"XMP DataXMP"))?.checked_mul(3)
        } else if is_webp(bytes) {
            webp_decoder_bytes(bytes, self.dims, self.color.has_alpha())
        } else if bytes.starts_with(b"II") || bytes.starts_with(b"MM") {
            let (decoded, compressed) = vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(bytes)?;
            // tiff 0.11.3 ModernJPEG retains a doubling vector, with capacity under twice the compressed length.
            decoded.checked_add(compressed.checked_mul(2)?)
        } else {
            Some(0)
        }
    }
}

/// Does `bytes` start with a WebP signature?
fn is_webp(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
}

/// The kind, declared length and data of each chunk of WebP `bytes`; the data of the last one may
/// be cut short.
fn webp_chunks(bytes: &[u8]) -> impl Iterator<Item = (&[u8], u64, &[u8])> {
    let mut rest = bytes.get(12..).unwrap_or_default();
    std::iter::from_fn(move || {
        let kind = rest.get(..4)?;
        let len = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?);
        let data = rest.get(8..)?;
        let data = data.get(..usize::try_from(len).ok()?).unwrap_or(data);
        rest = rest.get(8 + data.len() + data.len() % 2..).unwrap_or_default();
        Some((kind, u64::from(len), data))
    })
}

/// The bytes the decoder of WebP `bytes` of `w` × `h` pixels holds besides its output, which has
/// `alpha` or not. `None` when that overflows.
/// Still lossy images use 15/8 bytes per padded pixel for planes and macroblocks, plus alpha.
/// Animations peak at the largest of reading a lossy frame (its compressed data and three bytes
/// per padded pixel), decoding one (five bytes per padded pixel for lossy RGB, eight otherwise)
/// and drawing it (the RGBA canvas plus three bytes per padded frame pixel for lossy RGB, four
/// otherwise). Each step drops what the one before it held.
/// Lossless data is streamed without a copy; other first frames charge the first ANMF payload.
/// Metadata and later frames are not counted.
/// The lookup tables of a lossless image's entropy codes depend on its pixel data and are not counted.
fn webp_decoder_bytes(bytes: &[u8], (w, h): (u32, u32), alpha: bool) -> Option<u64> {
    // Lossy planes and lossless transforms are held in blocks of up to 16 × 16 pixels.
    let pixels = u64::from(w).checked_add(15)?.checked_mul(u64::from(h).checked_add(15)?)?;
    let find = |kind: &[u8]| webp_chunks(bytes).find(|(k, ..)| *k == kind).map(|(_, _, data)| data);
    // An animation's first frame is decoded on its own and drawn on an RGBA canvas.
    let (raster, data) = if let Some(data) = find(b"ANMF") {
        let size = data.get(6..12).map(|size| {
            let width = u32::from_le_bytes([size[0], size[1], size[2], 0]) + 1;
            let height = u32::from_le_bytes([size[3], size[4], size[5], 0]) + 1;
            (width.min(w), height.min(h))
        });
        let (fw, fh) = size.unwrap_or((w, h));
        let frame_pixels = u64::from(fw).checked_add(15)?.checked_mul(u64::from(fh).checked_add(15)?)?.min(pixels);
        let (decode, drawn, compressed) = match data.get(16..20) {
            Some(b"VP8 ") => (5, 3, data.len()),
            Some(b"VP8L") => (8, 4, 0),
            _ => (8, 4, data.len()),
        };
        // The compressed data is held beside the planes, macroblocks and alpha only.
        let reading = frame_pixels.checked_mul(3)?.checked_add(compressed as u64 * 3)?;
        let decoding = frame_pixels.checked_mul(decode)?.max(reading);
        let drawing = raster_bytes((w, h), 4)?.checked_add(frame_pixels.checked_mul(drawn)?)?;
        (decoding.max(drawing), &[][..])
    } else if let Some(data) = find(b"VP8 ") {
        // The luma and two quarter-size chroma planes use 3/2 bytes per padded pixel. Each 16 × 16
        // block also keeps a 30-byte MacroBlock in a doubling vector: 90 bytes with the old
        // allocation live, under 3/8 byte per pixel. Compressed alpha is decoded from RGBA.
        let plane = match find(b"ALPH").filter(|_| alpha).and_then(<[u8]>::first) {
            Some(flags) if flags & 3 == 0 => 1,
            Some(_) => 6,
            None => 0,
        };
        (pixels.checked_mul(15)?.div_ceil(8).checked_add(pixels.checked_mul(plane)?)?, data)
    } else {
        // The transforms, and the RGBA pixels that opaque ones are copied from.
        (pixels.checked_mul(if alpha { 1 } else { 5 })?, &[][..])
    };
    // Compressed lossy data is read into a doubling buffer, then copied.
    raster.checked_add(data.len() as u64 * 3)
}

/// The name of the GIF application extension that holds an ICC profile.
const GIF_ICC: &[u8] = b"ICCRGBG1012";

/// Does `bytes` start with a GIF signature?
fn is_gif(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
}

/// The longest application extension named `name` before the first image of GIF `bytes`, counted
/// in data bytes plus one for each block's length. The decoder drops the previous vector before each replacement.
fn gif_extension_bytes(bytes: &[u8], name: &[u8]) -> u64 {
    gif_extension_sizes(bytes, name).0
}

/// [`gif_extension_bytes`], and the data bytes alone of the last extension named `name`, which
/// is the one the decoder keeps.
fn gif_extension_sizes(bytes: &[u8], name: &[u8]) -> (u64, u64) {
    let palette = match bytes.get(10) {
        Some(flags) if flags & 0x80 != 0 => 3 << ((flags & 7) + 1),
        _ => 0,
    };
    let mut rest = bytes.get(13 + palette..).unwrap_or_default();
    let (mut longest, mut last) = (0, 0);
    while let [0x21, label, blocks @ ..] = rest {
        rest = blocks;
        let mut named = None;
        let (mut total, mut data_bytes) = (0, 0);
        while let Some((&len, data)) = rest.split_first() {
            let Some((block, after)) = data.split_at_checked(usize::from(len)) else { return (longest, last) };
            rest = after;
            match named {
                _ if len == 0 => break,
                None => {
                    named = Some(*label == 0xff && block == name);
                    if named == Some(true) {
                        last = 0;
                    }
                }
                Some(true) => {
                    total += u64::from(len) + 1;
                    data_bytes += u64::from(len);
                    longest = longest.max(total);
                    last = data_bytes;
                }
                Some(false) => {}
            }
        }
    }
    (longest, last)
}

/// PNG chunks with valid CRCs before the first pixel-data chunk, borrowed from the input.
fn png_chunks(bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    png_raw_chunks(bytes).filter_map(|(kind, data, checksum)| {
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(data);
        (crc.sum() == checksum).then_some((kind, data))
    })
}

/// The kind, data and declared CRC of each PNG chunk before the first pixel-data chunk.
fn png_raw_chunks(bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8], u32)> {
    let mut rest = bytes.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let len = usize::try_from(u32::from_be_bytes(rest.get(..4)?.try_into().ok()?)).ok()?;
        let kind = rest.get(4..8)?;
        if kind == b"IDAT" {
            return None;
        }
        let data = rest.get(8..8usize.checked_add(len)?)?;
        let checksum = u32::from_be_bytes(rest.get(8 + len..12usize.checked_add(len)?)?.try_into().ok()?);
        rest = rest.get(12usize.checked_add(len)?..)?;
        Some((kind, data, checksum))
    })
}

/// Read metadata under the decoder storage reservation, before the pixel decoder is created.
fn recode_icc(bytes: &[u8], codec_bytes: u64, budget: &ImageBudget) -> image::ImageResult<Option<Vec<u8>>> {
    if bytes.starts_with(b"\x89PNG") {
        // The PNG reader silently ignores a profile that exceeds its metadata limit. Read the
        // compressed chunk here so that a budget refusal cannot silently discard a supported profile.
        let Some((_, data)) = png_chunks(bytes).find(|(kind, _)| *kind == b"iCCP") else { return Ok(None) };
        let Some(name) = data.iter().position(|&b| b == 0) else { return Ok(None) };
        if !(1..=79).contains(&name) || data.get(name + 1) != Some(&0) {
            return Ok(None);
        }
        let extra = budget.reserve(budget.remaining.get());
        let available = codec_bytes + extra.as_ref().map_or(0, |r| r.bytes);
        // Bound Vec growth, including simultaneous old and new capacities, and inflate scratch.
        let budget_cap = available / 4;
        let cap = budget_cap.min(MAX_ICC as u64);
        let mut profile = Vec::new();
        let inflated = flate2::read::ZlibDecoder::new(&data[name + 2..]).take(cap + 1).read_to_end(&mut profile);
        if profile.len() as u64 > cap {
            if budget_cap >= MAX_ICC as u64 {
                // Optional metadata beyond the supported profile size does not invalidate pixels.
                return Ok(None);
            }
            // Discard the partial allocation before measuring without retaining the profile. An
            // oversized or corrupt optional profile does not justify refusing the pixels.
            drop(profile);
            let mut decoder = flate2::read::ZlibDecoder::new(&data[name + 2..]).take(MAX_ICC as u64 + 1);
            let mut scratch = [0; 4096];
            let mut measured = 0;
            loop {
                match decoder.read(&mut scratch) {
                    Ok(0) => break,
                    Ok(len) => measured += len,
                    Err(_) => return Ok(None),
                }
                if measured > MAX_ICC {
                    return Ok(None);
                }
            }
            // A supported profile still has to fit the budget to be retained.
            return Err(image::ImageError::Limits(image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory)));
        }
        // Corrupt optional metadata does not invalidate the pixels. Discard partial profiles too.
        if inflated.is_err() {
            return Ok(None);
        }
        return Ok(Some(profile));
    }
    // Optional metadata that can't be read does not invalidate the pixels.
    let Some(extraction) = profile_extraction_bytes(bytes) else { return Ok(None) };
    let _extraction = budget
        .reserve(extraction)
        .ok_or_else(|| image::ImageError::Limits(image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory)))?;
    Ok(source_icc(bytes))
}

/// The most bytes [`source_icc`] holds while it reads the profile of image `bytes`, from the length
/// the file declares. What a JPEG or GIF decoder itself holds is counted by
/// [`RecodeHeader::codec_bytes`] instead. `None` without a profile that lies within the file, and
/// for a WebP or GIF profile longer than [`MAX_ICC`], which [`valid_icc`] refuses (a TIFF's is
/// at most [`MAX_ICC`] bytes, and a JPEG's segments can't hold more).
fn profile_extraction_bytes(bytes: &[u8]) -> Option<u64> {
    match vectorcraft_doc::cmyk::image_format(bytes)? {
        // The assembled profile starts at 1000 bytes and doubles, with the old allocation live.
        ImageFormat::Jpeg => {
            let len = jpeg_segments(bytes).filter(is_icc_segment).map(|(_, data)| data.len() as u64).sum::<u64>();
            (len > 0).then(|| (len * 3).max(1000))
        }
        // The tag's value buffer and its copy.
        ImageFormat::Tiff => vectorcraft_doc::cmyk::tiff_icc_profile_stored_len(bytes)?.checked_mul(2),
        ImageFormat::WebP => {
            let (_, len, data) = webp_chunks(bytes).find(|(kind, ..)| *kind == b"ICCP")?;
            (data.len() as u64 == len && len <= MAX_ICC as u64).then_some(len)
        }
        // The copy of the profile the decoder holds.
        // The decoder keeps the last profile; the longest extension stays the bound of its copy.
        ImageFormat::Gif => {
            let (held, profile) = gif_extension_sizes(bytes, GIF_ICC);
            (profile > 0 && profile <= MAX_ICC as u64).then_some(held)
        }
        _ => None,
    }
}

/// Is this JPEG segment (its marker and payload) a part of an ICC profile?
fn is_icc_segment((marker, data): &(u8, &[u8])) -> bool {
    *marker == 0xe2 && data.starts_with(b"ICC_PROFILE\0")
}

/// Detect ICC segments even if they don't assemble into a profile, skipping inter-segment padding.
fn jpeg_has_icc(bytes: &[u8]) -> bool {
    jpeg_segments_inner(bytes, true).any(|segment| is_icc_segment(&segment))
}

/// The width and height the header of image `bytes` declares ([`recode_header`]): read from the
/// bytes of a PNG, JPEG or GIF, by a decoder for other formats. `None` when it can't be read.
pub(crate) fn header_size(bytes: &[u8]) -> Option<(u32, u32)> {
    recode_header(bytes).map(|h| h.dims)
}

fn recode_header(bytes: &[u8]) -> Option<RecodeHeader> {
    use image::ColorType as C;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        if bytes.get(12..16)? != b"IHDR" {
            return None;
        }
        let be = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let deep = *bytes.get(24)? == 16;
        let alpha = png_chunks(bytes).any(|(kind, _)| kind == b"tRNS");
        let color = match (*bytes.get(25)?, deep, alpha) {
            (0, false, false) => C::L8,
            (0 | 4, false, _) => C::La8,
            (0, true, false) => C::L16,
            (0 | 4, true, _) => C::La16,
            (2 | 3, false, false) => C::Rgb8,
            (2 | 3 | 6, false, _) => C::Rgba8,
            (2, true, false) => C::Rgb16,
            (2 | 6, true, _) => C::Rgba16,
            _ => return None,
        };
        return Some(RecodeHeader { dims: (be(16)?, be(20)?), color, profile: png_chunks(bytes).any(|(kind, _)| kind == b"iCCP") });
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let (_, frame) = jpeg_segments(bytes).find(|&(marker, _)| is_frame(marker))?;
        let be = |at: usize| Some(u32::from(u16::from_be_bytes(frame.get(at..at + 2)?.try_into().ok()?)));
        let color = if *frame.get(5)? == 1 { C::L8 } else { C::Rgb8 };
        return Some(RecodeHeader { dims: (be(3)?, be(1)?), color, profile: jpeg_segments(bytes).any(|s| is_icc_segment(&s)) });
    }
    if is_gif(bytes) {
        // Constructing the decoder reads the profile and XMP extensions.
        let le = |at: usize| Some(u32::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
        return Some(RecodeHeader { dims: (le(6)?, le(8)?), color: C::Rgba8, profile: gif_extension_bytes(bytes, GIF_ICC) > 0 });
    }
    let reader = image_reader(bytes).ok()?;
    let decoder = reader.into_decoder().ok()?;
    Some(RecodeHeader { dims: decoder.dimensions(), color: decoder.color_type(), profile: true })
}

/// Encoded image `bytes` placed `size` points wide and high, as the Compression settings `c` ask:
/// resampled when its resolution is above the threshold, compressed with ZIP or JPEG, its colours
/// converted by `convert` (colour images). Pixels that keep their colours keep the ICC profile
/// they carry when `profiles` keeps it ([`SourceProfiles::Keep`]); with `to_srgb`, pixels in a
/// gray or RGB profile other than sRGB are converted from it to sRGB instead ([`ToSrgb`]), and
/// colour ones then by `convert`, or without it by the conversion `to_srgb` gives
/// ([`ToSrgb::then`]); grey ones keep their profile unless the destination is sRGB
/// ([`ToSrgb::grey`]). `interpolate` lets viewers smooth it. An image of more pixels than are
/// written ([`MAX_EMBED_PIXELS`]) is never kept as it is ([`Recoded::oversize`]): it is scaled
/// down to fit ([`fit_size`], [`fitted`]) before the settings apply. Decoding, classification,
/// profile conversion, and the selected encoding path each fit one memory budget ([`max_recode_bytes`]); otherwise
/// the image is [`Recoded::budget_refused`]. An image that can't be decoded is kept as it is, with a
/// warning when its pixels were to be converted to sRGB. When `convert` was to convert its
/// colors, it is [`Recoded::unconverted`] if its header can't be read (it may be in color) or it
/// is refused by the budget; a color image whose pixel data can't be read is not. When an
/// oversized image's profile parses but its transform fails, the fitted source samples are
/// written without that profile, with a conversion warning.
pub(crate) fn recode(
    bytes: &Arc<Vec<u8>>,
    size: (f64, f64),
    c: &CompressionSettings,
    interpolate: bool,
    convert: Option<&Pixels>,
    output: ImageOutput,
) -> Recoded {
    let ImageOutput { profiles, to_srgb, sixteen_bit, keeps_rgb } = output;
    let keep = Recoded { unconverted: convert.is_some(), ..Recoded::default() };
    let Some(header) = recode_header(bytes) else { return unreadable_header(bytes, keep) };
    let original = header.color;
    let source_dims = header.dims;
    let jpeg = bytes.starts_with(&[0xff, 0xd8]);
    let dims = fit_size(source_dims, max_embed_pixels());
    let oversize = dims != source_dims;
    let grey = !original.has_color();
    let keep = Recoded { oversize: oversize.then_some(source_dims), unconverted: convert.is_some() && !grey, ..keep };
    let compatibility = (!sixteen_bit && original.bits_per_pixel() > 8 * u16::from(original.channel_count()))
        || (!jpeg && header.profile && profiles != SourceProfiles::Keep)
        || (!jpeg && !bytes.starts_with(b"\x89PNG"));
    // Apply the gray policy before deciding whether any decoding is needed.
    let then = to_srgb.and_then(|t| t.then);
    let to_srgb = to_srgb.filter(|t| !grey || t.grey);
    let convert = convert.filter(|_| !grey);
    let color_rule = rule(c, if grey { Kind::Gray } else { Kind::Color });
    let mono_rule = grey.then(|| rule(c, Kind::Mono));
    // An image kept as it is needs neither a decoder nor a raster reservation here: the exporter
    // writes a JPEG's data unchanged and decodes the other formats within their own budget.
    if !compatibility
        && !oversize
        && convert.is_none()
        && (!header.profile || to_srgb.is_none())
        && kept(&color_rule, dims, size, jpeg)
        && mono_rule.as_ref().is_none_or(|m| kept(m, dims, size, jpeg) && m.instead == color_rule.instead)
    {
        return Recoded { warning: color_rule.instead, ..keep };
    }
    let budget = ImageBudget::new(bytes);
    let input = Raster {
        dims: source_dims,
        bpp: u64::from(original.bytes_per_pixel()),
        alpha: original.has_alpha(),
        gray: grey,
        opaque: !original.has_alpha(),
    };
    let refused_early = || Recoded {
        budget_refused: Some(source_dims),
        warning: (header.profile && to_srgb.is_some_and(|t| !grey || t.grey)).then_some(UNDECODED),
        unconverted: convert.is_some() && !grey,
        ..Recoded::default()
    };
    let Some(decoded_bytes) = input.bytes() else { return refused_early() };
    let Some(decoded) = budget.reserve(decoded_bytes) else { return refused_early() };
    // Reserve decoder-owned storage before construction, including profile probes and rereads.
    let Some(codec_bytes) = header.codec_bytes(bytes) else { return refused_early() };
    let Some(codec) = budget.reserve(codec_bytes) else { return refused_early() };
    let kept = |rule: &Rule| !oversize && kept(rule, dims, size, jpeg);

    // Pixels in a profile they are converted from are decoded, whatever the Compression settings.
    // Grey pixels keep their profile unless the destination is sRGB ([`ToSrgb::grey`]).
    // Converted to the destination as sRGB, as before, when the profile can't be read; an image
    // scaled down to fit reports the failed conversion as a note.
    let mut note = None;
    // A profile that is neither converted from nor kept is not read.
    let source_icc = if header.profile && (to_srgb.is_some() || (profiles == SourceProfiles::Keep && convert.is_none())) {
        match recode_icc(bytes, codec_bytes, &budget) {
            // One of another color space, or malformed, is not used either.
            Ok(profile) => profile.filter(|icc| valid_icc(icc, if grey { *b"GRAY" } else { *b"RGB " })),
            Err(image::ImageError::Limits(_)) => return refused_early(),
            Err(_) => return keep,
        }
    } else {
        None
    };
    let Some(_profile) = budget.reserve(source_icc.as_ref().map_or(0, |p| p.capacity() as u64 + p.len() as u64 * 2)) else { return refused_early() };
    let source = match to_srgb.and_then(|t| Some((source_profile(source_icc.as_deref(), if grey { *b"GRAY" } else { *b"RGB " })?, t))) {
        Some((Some(p), t)) => Some((p, t)),
        Some((None, _)) if convert.is_some() => {
            note = Some(CONVERTED_AS_SRGB.into());
            None
        }
        Some((None, _)) if oversize => {
            note = Some(UNCONVERTED.into());
            None
        }
        Some((None, _)) => return Recoded { warning: Some(UNCONVERTED), ..Recoded::default() },
        None => None,
    };
    // Pixels that can't be decoded are kept as they are, with a warning when they were to be
    // converted.
    let keep = Recoded { warning: source.as_ref().map(|_| UNDECODED), unconverted: false, ..keep };
    // A refused allocation omits the image, even if decoding or conversion already succeeded.
    let refused =
        || Recoded { budget_refused: Some(source_dims), warning: keep.warning, unconverted: convert.is_some() && !grey, ..Recoded::default() };
    if !compatibility
        && source.is_none()
        && convert.is_none()
        && kept(&color_rule)
        && mono_rule.as_ref().is_none_or(|m| kept(m) && m.instead == color_rule.instead)
    {
        return Recoded { warning: color_rule.instead, ..keep };
    }

    let defer_encoding = grey && source.is_some();
    let peak = |selected: Option<(Kind, &Rule)>, encoding: bool| {
        let writing = selected.map_or(&color_rule, |(_, rule)| rule);
        let alternate = mono_rule.as_ref().filter(|_| selected.is_none());
        let (mut peak, mut fitted) = fit_peak(input, dims, grey)?;
        if let Some((_, t)) = &source {
            let deep = original.bits_per_pixel() > 8 * u16::from(original.channel_count());
            let mono = grey && selected.is_none_or(|(kind, _)| kind == Kind::Mono);
            let (converted, output) = profile_peak(fitted, mono, deep)?;
            peak = peak.max(converted);
            // Converted pixels are packed at their own size and depth only when a rule that can
            // apply keeps them as they are, losslessly, with nothing converting them further.
            // Converted monochrome levels may take the Gray rule.
            let native = |r: &Rule| kept(r) && convert.is_none() && then.is_none() && jpeg_quality(r, jpeg).is_none();
            let gray_rule = mono.then(|| self::rule(c, Kind::Gray));
            if native(writing) || alternate.is_some_and(native) || gray_rule.as_ref().is_some_and(native) {
                peak = peak.max(native_peak(output, deep && t.sixteen_bit)?);
            }
            // The ICC transform can fail and fall back to the original pixel layout.
            fitted = output;
            if jpeg && kept(writing) && convert.is_none() && then.is_none() {
                peak = peak.max(output.bytes()?.checked_add(bytes.len() as u64)?);
            }
        }
        if encoding {
            for rule in std::iter::once(writing).chain(alternate) {
                peak = peak.max(recode_peak(fitted, rule, size, jpeg, convert, source.as_ref().map(|(_, t)| *t), oversize)?);
            }
            // Compatibility packing can retain native sample depth, so reserve its peak too.
            // Pixels that are converted are not packed at that depth.
            if compatibility && !oversize && convert.is_none() && source.is_none() && (kept(writing) || alternate.is_some_and(kept)) {
                let deep = sixteen_bit && original.bits_per_pixel() > 8 * u16::from(original.channel_count());
                peak = peak.max(native_peak(input, deep)?);
            }
        }
        Some(peak.saturating_sub(decoded_bytes.checked_add(codec_bytes)?))
    };
    // Classify gray pixels before charging for a compression rule they may not use.
    // Decoder storage is gone before the classification copy is made.
    let classify_first = grey;
    let initial = if classify_first { raster_bytes(source_dims, 2).map(|n| n.saturating_sub(codec_bytes)) } else { peak(None, !defer_encoding) };
    let Some(mut workspace) = initial.and_then(|bytes| budget.reserve(bytes)) else { return refused() };

    // The raster reservation covers the destination of the decode. Codec-private scratch is
    // charged separately when it bypasses the decoder's limits.
    let decode_failure = |err| {
        if matches!(err, image::ImageError::Limits(_)) {
            refused()
        } else {
            Recoded { warning: keep.warning, oversize: keep.oversize, ..Recoded::default() }
        }
    };
    let codec_alloc = budget.remaining.get() + workspace.bytes + codec.bytes;
    let img = match reread_recode(bytes, decoded_bytes, codec_bytes, codec_alloc) {
        Ok(img) => img,
        Err(err) => return decode_failure(err),
    };
    let mut kind = if !grey {
        Kind::Color
    } else if bilevel(&img) {
        Kind::Mono
    } else {
        Kind::Gray
    };
    let mut rule = self::rule(c, kind);
    if !compatibility && kept(&rule) && convert.is_none() && source.is_none() {
        return Recoded { warning: rule.instead, ..keep };
    }
    if classify_first {
        drop(workspace);
        workspace = match peak(Some((kind, &rule)), !defer_encoding).and_then(|bytes| budget.reserve(bytes)) {
            Some(reservation) => reservation,
            None => return refused(),
        };
    }
    let mut img = if oversize { fitted(img, dims, grey) } else { img };
    // Converted from its profile: then by `convert`, else by the conversion `to_srgb` gives.
    let mut from_profile = false;
    if let Some((p, t)) = &source {
        let srgb = match into_srgb(img, p, t.intent) {
            Some(s) => Some(s),
            None if convert.is_some() => {
                // Converted to the destination as sRGB: decoded again (a colour image), as the
                // conversion took the pixels.
                note = Some(CONVERTED_AS_SRGB.into());
                None
            }
            None if oversize => {
                // The conversion consumed the pixels. Reread and fit them in their own colors,
                // as for an unreadable profile, and report the failed conversion.
                note = Some(UNCONVERTED.into());
                None
            }
            None => return Recoded { warning: Some(UNCONVERTED), ..keep },
        };
        img = match srgb {
            Some((srgb, changed)) => {
                // The converted levels of a black-and-white image may be grey.
                if kind == Kind::Mono && !bilevel(&srgb) {
                    (kind, rule) = (Kind::Gray, self::rule(c, Kind::Gray));
                }
                from_profile = true;
                // Written as it is only when nothing converts it further.
                let as_is = kept(&rule) && convert.is_none() && then.is_none();
                // A JPEG kept as JPEG whose samples the conversion leaves unchanged (an sRGB
                // profile): its JPEG data, without the profile (and, with `Remove`, without its
                // segments: encoded again when those can't be taken out).
                if !changed
                    && as_is
                    && jpeg
                    && let Some(data) = jpeg_data(bytes, profiles == SourceProfiles::Remove)
                {
                    let image = Image::from_jpeg_with_icc(data.into(), None, interpolate).ok();
                    return Recoded { image, warning: rule.instead, ..keep };
                }
                // Not resampled and lossless: written at its own depth.
                if as_is && jpeg_quality(&rule, jpeg).is_none() {
                    let image = from_decoded(srgb, None, interpolate, t.sixteen_bit);
                    return Recoded { image, warning: rule.instead, ..keep };
                }
                srgb
            }
            None => match reread_recode(bytes, decoded_bytes, codec_bytes, codec_alloc) {
                Ok(img) => {
                    if oversize {
                        fitted(img, dims, grey)
                    } else {
                        img
                    }
                }
                Err(err) => return decode_failure(err),
            },
        };
    }
    drop(codec);
    let convert = if from_profile { convert.or_else(|| then.and_then(crate::output::ColorOut::tagged_pixels)) } else { convert };
    if defer_encoding {
        // The transform can change monochrome levels to gray. Charge only the rule selected
        // by its actual output, before the settings resize or pack those pixels.
        let color = img.color();
        let current = Raster {
            dims: (img.width(), img.height()),
            bpp: u64::from(color.bytes_per_pixel()),
            alpha: color.has_alpha(),
            gray: grey,
            opaque: input.opaque,
        };
        drop(workspace);
        let encoding_peak = recode_peak(current, &rule, size, jpeg, convert, source.as_ref().map(|(_, t)| *t), oversize);
        workspace = match encoding_peak.and_then(|n| budget.reserve(n.saturating_sub(decoded_bytes))) {
            Some(reservation) => reservation,
            None => return refused(),
        };
    }
    // Keep the source profile only when no profile or destination conversion was attempted.
    // A failed profile transform also drops it, even though the source samples are retained.
    let want = if kind == Kind::Color { *b"RGB " } else { *b"GRAY" };
    let keeps = profiles == SourceProfiles::Keep && convert.is_none() && source.is_none();
    let icc = source_icc.filter(|_| keeps).filter(|icc| valid_icc(icc, want));
    if compatibility && !oversize && kept(&rule) && convert.is_none() && source.is_none() {
        let image = from_decoded(img, icc, interpolate, sixteen_bit);
        return Recoded { image, warning: rule.instead, note, ..keep };
    }
    let rgb_icc = icc.is_some() && kind == Kind::Color;
    let keeps_rgb = keeps_rgb && kind == Kind::Color;
    let mut rgba = resample(img, &rule, sized(&rule, dims, size)).into_rgba8();
    if kind == Kind::Mono {
        // Resampling greys the edges: back to black and white.
        for p in rgba.pixels_mut() {
            let v = if p[0] >= 128 { 255 } else { 0 };
            (p[0], p[1], p[2]) = (v, v, v);
        }
    }
    if let Some(p) = convert {
        p.rgb_in_place(&mut rgba);
    }
    let (width, height) = rgba.dimensions();
    let opaque = rgba.pixels().all(|p| p[3] == 255);
    // The resize and ICC scratch are gone. Keep only the live encoding reservation while
    // the JPEG encoder adds its compressed stream to the same budget.
    drop(workspace);
    drop(decoded);
    let encoding = encode_bytes((width, height), matches!(convert, Some(Pixels::Cmyk(_))), grey, !opaque);
    let Some(_encoding) = encoding.and_then(|bytes| budget.reserve(bytes)) else { return refused() };
    let jpeg = jpeg_quality(&rule, jpeg)
        .filter(|_| opaque)
        .map(|q| {
            let gray = kind != Kind::Color || (!keeps_rgb && neutral(&rgba) && !rgb_icc);
            budgeted_jpeg(&rgba, gray, q, interpolate, convert, icc.as_deref(), &budget)
        })
        .transpose();
    let Ok(jpeg) = jpeg else { return refused() };
    let image = jpeg.flatten().or_else(|| from_rgba(rgba.as_raw(), width, height, interpolate, convert, icc, keeps_rgb));
    let unconverted = image.is_none() && convert.is_some();
    Recoded { image, warning: rule.instead, note, unconverted, ..keep }
}

/// A colorized image's coverage (one sample a pixel, `w` × `h`, see
/// [`ImageBlob::coverage`]) placed `size` points wide and high, resampled as the Compression
/// settings `c` ask for monochrome images (when every sample is 0 or 255) or grayscale ones.
pub(crate) fn coverage_sized(w: u32, h: u32, cover: Vec<u8>, size: (f64, f64), c: &CompressionSettings) -> Option<(u32, u32, Vec<u8>)> {
    let mono = vectorcraft_doc::bilevel_coverage(cover.iter().copied());
    let rule = rule(c, if mono { Kind::Mono } else { Kind::Gray });
    let to = sized(&rule, (w, h), size);
    if to == (w, h) {
        return Some((w, h, cover));
    }
    let img = DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, cover)?);
    let mut out = resample(img, &rule, to).into_luma8();
    if mono {
        // Resampling greys the edges: back to covered and not.
        for p in out.pixels_mut() {
            p[0] = if p[0] >= 128 { 255 } else { 0 };
        }
    }
    let (w, h) = out.dimensions();
    Some((w, h, out.into_raw()))
}

/// The common grid for the color raster and every ink of a separated PSD. Use the color
/// downsampling settings, so process and spot pixels line up even if gray settings differ.
pub(crate) fn psd_grid(c: &CompressionSettings, dims: (u32, u32), size: (f64, f64)) -> (u32, u32) {
    sized(&rule(c, Kind::Color), dims, size)
}

/// Resample process ink samples without treating the fourth channel as alpha.
pub(crate) fn psd_process_sized(inks: Inks, c: &CompressionSettings, to: (u32, u32)) -> Option<Vec<u8>> {
    resampled_inks(inks, None, &rule(c, Kind::Color), to).ok().map(|(samples, _)| samples)
}

/// Resample a named ink's coverage to the same grid and with the same filter as the process inks.
pub(crate) fn psd_plate_sized(samples: Vec<u8>, (width, height): (u32, u32), c: &CompressionSettings, to: (u32, u32)) -> Option<Vec<u8>> {
    if (width, height) == to {
        return Some(samples);
    }
    let img = DynamicImage::ImageLuma8(image::GrayImage::from_raw(width, height, samples)?);
    Some(resample_channels(img, &rule(c, Kind::Color), to).into_luma8().into_raw())
}

/// An opaque colorized image's darkness `dark` and its own `alpha` (one sample a pixel each,
/// `w` × `h`, see [`ImageBlob::darkness_and_alpha`]) placed `size` points wide and high, resampled
/// as [`coverage_sized`] resamples the darkness. The alpha is resampled the same way, and the
/// darkness under clear pixels doesn't count where neighbors blend: it is multiplied by the alpha
/// before resampling and divided by the resampled alpha after, as [`resampled_inks`] does.
pub(crate) fn darkness_sized(
    w: u32,
    h: u32,
    dark: Vec<u8>,
    alpha: Option<Vec<u8>>,
    size: (f64, f64),
    c: &CompressionSettings,
) -> Option<vectorcraft_doc::DarknessAndAlpha> {
    let Some(alpha) = alpha else {
        return coverage_sized(w, h, dark, size, c).map(|(w, h, dark)| (w, h, dark, None));
    };
    let mono = vectorcraft_doc::bilevel_coverage(dark.iter().copied());
    let rule = rule(c, if mono { Kind::Mono } else { Kind::Gray });
    let to = sized(&rule, (w, h), size);
    if to == (w, h) {
        return Some((w, h, dark, Some(alpha)));
    }
    let weighted = resampling(&rule) != Resample::Filter(FilterType::Nearest);
    let mut dark = dark;
    if weighted {
        for (d, &a) in dark.iter_mut().zip(&alpha) {
            *d = ((u16::from(*d) * u16::from(a) + 127) / 255) as u8;
        }
    }
    let gray = |v: Vec<u8>| Some(resample(DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, v)?), &rule, to).into_luma8().into_raw());
    let alpha = gray(alpha)?;
    let mut dark = gray(dark)?;
    for (d, &a) in dark.iter_mut().zip(&alpha) {
        if weighted {
            *d = if a == 0 { 0 } else { ((u32::from(*d) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8 };
        }
        // Resampling grays the edges of a mono image: back to its two tints.
        if mono {
            *d = if *d >= 128 { 255 } else { 0 };
        }
    }
    Some((to.0, to.1, dark, Some(alpha)))
}

/// [`recode`] of CMYK image `blob` ([`ImageBlob::cmyk`]): a JPEG already as asked is kept as it
/// is when its numbers are (`convert` is `None`); otherwise its ink amounts are resampled,
/// converted by `convert` and compressed again. With `alpha` (one sample a pixel, see
/// [`mask_alpha`]) the image is lossless and carries it as its soft mask; `None` then when its
/// inks can't be read. When its numbers are kept, the image is tagged as `tag` says, and is
/// untagged without a profile; converted pixels are never tagged with it.
/// With `convert`, an image whose inks can't be read or written is [`Recoded::unconverted`], and
/// [`Recoded::no_memory`] too when there isn't enough memory for them.
pub(crate) fn recode_cmyk(
    blob: &ImageBlob,
    size: (f64, f64),
    c: &CompressionSettings,
    interpolate: bool,
    convert: Option<&CmykPixels>,
    alpha: Option<Vec<u8>>,
    tag: CmykTag<'_>,
) -> Recoded {
    let rule = rule(c, Kind::Color);
    let jpeg = jpeg_components(&blob.bytes).is_some();
    let icc = tag.icc().filter(|_| convert.is_none());
    let mut strip_failed = false;
    if jpeg && convert.is_none() && alpha.is_none() {
        let dims = ImageReader::with_format(Cursor::new(blob.bytes.as_slice()), ImageFormat::Jpeg).into_dimensions().ok();
        // The JPEG data as it is (without its `ICC_PROFILE` segments with `CmykTag::Removed`: its
        // inks are compressed with ZIP when those can't be taken out), tagged with `icc` rather than
        // with its own segments; one larger than [`MAX_EMBED_PIXELS`] is not written.
        if let Some((w, h)) = dims.filter(|d| kept(&rule, *d, size, true)) {
            if let Some(data) = jpeg_data(&blob.bytes, tag == CmykTag::Removed) {
                let image = (u64::from(w) * u64::from(h) <= MAX_EMBED_PIXELS)
                    .then(|| Image::from_jpeg_with_icc(data.into(), icc.map(|i| i.to_vec().into()), interpolate).ok())
                    .flatten();
                return Recoded { image, warning: rule.instead, ..Recoded::default() };
            }
            strip_failed = true;
        }
    }
    // Inks that can't be read can't be converted: the image is not to be kept as it is.
    let unconverted = Recoded { unconverted: true, ..Recoded::default() };
    let inks = match blob.try_cmyk() {
        Ok(Some(inks)) => inks,
        Ok(None) if convert.is_some() => return unconverted,
        Ok(None) => return Recoded { warning: Some(if jpeg { CMYK_KEPT } else { CMYK_RGB }), ..Recoded::default() },
        Err(TooLarge) if convert.is_some() => return Recoded { no_memory: true, ..unconverted },
        Err(TooLarge) if jpeg => return Recoded { warning: Some(CMYK_KEPT_NO_MEMORY), ..Recoded::default() },
        Err(TooLarge) => return Recoded { warning: Some(CMYK_RGB_NO_MEMORY), no_memory: true, ..Recoded::default() },
    };
    let (width, height) = sized(&rule, (inks.width, inks.height), size);
    let (inks, alpha) = match resampled_inks(inks, alpha, &rule, (width, height)) {
        Ok(r) => r,
        Err(_) if convert.is_some() => return unconverted,
        Err(warning) => return Recoded { warning, ..Recoded::default() },
    };
    let (samples, space) = match convert {
        Some(p) => p.convert(&inks),
        None => (inks, ImageColorspace::Cmyk),
    };
    // JPEG needs opaque pixels. If stripping metadata prevented passthrough, use lossless
    // compression to preserve the decoded ink values.
    let image = jpeg_quality(&rule, jpeg)
        .filter(|_| alpha.is_none() && !strip_failed)
        .and_then(|q| to_jpeg(&samples, space, width, height, q, interpolate, icc));
    let alpha = alpha.map(Arc::new);
    let image = image.or_else(|| lossless(samples, alpha.clone(), space, width, height, interpolate, icc));
    let written_alpha = image.as_ref().and(alpha).map(|a| (width, height, a));
    let unconverted = image.is_none() && convert.is_some();
    let warning = if strip_failed && image.is_some() { Some(JPEG_TO_ZIP) } else { rule.instead };
    Recoded { image, written_alpha, warning, unconverted, ..Recoded::default() }
}

/// Ink amounts (four bytes a pixel) and their alpha (one byte a pixel), if any.
type InksAndAlpha = (Vec<u8>, Option<Vec<u8>>);

/// Whether resampling an image of `dims` pixels to `to` as `r` says blends neighboring pixels, so that
/// their alpha has to weigh their inks.
fn weighs_alpha(r: &Rule, dims: (u32, u32), to: (u32, u32)) -> bool {
    to != dims && resampling(r) != Resample::Filter(FilterType::Nearest)
}

/// Ink amounts `inks` and their `alpha` (one sample a pixel) resampled to `to` as `r` says. The
/// inks under clear pixels don't count where neighbors blend: they are multiplied by the alpha
/// before resampling and divided by the resampled alpha after. `Err` with the warning when they
/// can't be read.
fn resampled_inks(inks: Inks, alpha: Option<Vec<u8>>, r: &Rule, to: (u32, u32)) -> Result<InksAndAlpha, Option<&'static str>> {
    let dims = (inks.width, inks.height);
    let weighted = weighs_alpha(r, dims, to);
    let mut data = inks.data;
    let alpha = match alpha.map(|a| image::GrayImage::from_raw(dims.0, dims.1, a)) {
        Some(Some(a)) => {
            if weighted {
                premultiply::<4>(&mut data, a.as_raw());
            }
            Some(resample(DynamicImage::ImageLuma8(a), r, to).into_luma8().into_raw())
        }
        Some(None) => return Err(None),
        None => None,
    };
    // The four inks resample as the four channels of an RGBA image do, each on its own.
    let img = image::RgbaImage::from_raw(dims.0, dims.1, data).ok_or(Some(CMYK_RGB))?;
    let mut inks = resample_channels(DynamicImage::ImageRgba8(img), r, to).into_rgba8().into_raw();
    if let Some(a) = alpha.as_deref().filter(|_| weighted) {
        unpremultiply::<4>(&mut inks, a);
    }
    Ok((inks, alpha))
}

/// The pixels of a separated image as they are written ([`plates_sized`]).
pub(crate) struct SizedPlates {
    /// The width in pixels after resampling, shared by the process inks, spot plates and soft mask.
    pub width: u32,
    /// The height in pixels after resampling, shared by the process inks, spot plates and soft mask.
    pub height: u32,
    /// The amounts of the process inks, four bytes a pixel.
    pub inks: Vec<u8>,
    /// The spot plates, one byte a pixel each.
    pub spots: Vec<Vec<u8>>,
    /// The soft mask, one byte a pixel, when the image has one.
    pub alpha: Option<Vec<u8>>,
}

/// The spot plates `kept` of separated image `image` placed `size` points wide and high, and its
/// process inks with its other spot plates in them, resampled as the Compression settings `c` ask
/// for color images, with its `alpha` (one sample a pixel) as [`resampled_inks`] does. `None` when
/// they can't be read or are more pixels than are written ([`MAX_EMBED_PIXELS`]).
pub(crate) fn plates_sized(
    image: &Separated,
    kept: &[&InkPlate],
    alpha: Option<&[u8]>,
    size: (f64, f64),
    c: &CompressionSettings,
) -> Option<SizedPlates> {
    let rule = rule(c, Kind::Color);
    let dims = (image.width, image.height);
    let to = sized(&rule, dims, size);
    if u64::from(to.0) * u64::from(to.1) > max_embed_pixels() {
        return None;
    }
    let own = |name: &str| kept.iter().any(|p| p.name == name);
    let [c, m, y, k] = PROCESS_PLATES.map(|plate| image.coverage(plate, &own));
    let inks = c.into_iter().zip(m).zip(y).zip(k).flat_map(|(((c, m), y), k)| [c, m, y, k]).collect();
    let (inks, sized_alpha) = resampled_inks(Inks::new(image.width, image.height, inks)?, alpha.map(<[u8]>::to_vec), &rule, to).ok()?;
    let weights = alpha.zip(sized_alpha.as_deref()).filter(|_| weighs_alpha(&rule, dims, to));
    let plate = |p: &&InkPlate| {
        let mut data = p.data.clone();
        if let Some((alpha, _)) = weights {
            premultiply::<1>(&mut data, alpha);
        }
        let gray = image::GrayImage::from_raw(image.width, image.height, data)?;
        let mut plate = resample(DynamicImage::ImageLuma8(gray), &rule, to).into_luma8().into_raw();
        if let Some((_, alpha)) = weights {
            unpremultiply::<1>(&mut plate, alpha);
        }
        Some(plate)
    };
    let spots = kept.iter().map(plate).collect::<Option<Vec<_>>>()?;
    Some(SizedPlates { width: to.0, height: to.1, inks, spots, alpha: sized_alpha })
}

/// The most one image read here may allocate (bytes), as the image reader allows by default.
const MAX_DECODE: u64 = 512 << 20;

/// The decoder limits of an image read here: [`MAX_DECODE`] bytes.
fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_alloc = Some(MAX_DECODE);
    l
}

/// `bytes` decoded within [`limits`]: an image whose header asks for more is not decoded.
fn decoded(bytes: &[u8]) -> Option<DynamicImage> {
    decoded_within(bytes).ok()
}

/// `bytes` decoded like [`decoded`]; on failure, whether the decoder stopped at [`limits`]
/// (`true`) rather than at data it can't read (`false`).
fn decoded_within(bytes: &[u8]) -> Result<DynamicImage, bool> {
    let mut r = image_reader(bytes).map_err(|e| matches!(e, image::ImageError::Limits(_)))?;
    r.limits(limits());
    r.decode().map_err(|e| matches!(e, image::ImageError::Limits(_)))
}

/// The bytes the JPEG decoder holds besides its output while it decodes JPEG `bytes` of `w` × `h`
/// pixels and `channels` components: its input copy, its copies of the metadata segments, its row
/// buffers ([`jpeg_row_bytes`]), and for progressive or separate-component scans two bytes a
/// coefficient for each component of every pixel, with sides rounded up to 32 (the largest MCU).
/// `None` when that overflows.
fn jpeg_decoder_bytes(bytes: &[u8], (w, h): (u32, u32), channels: u8) -> Option<u64> {
    let copy = u64::try_from(bytes.len()).ok()?.checked_add(jpeg_metadata_bytes(bytes))?.checked_add(jpeg_row_bytes(bytes, w)?)?;
    let Some(components) = coefficient_components(bytes) else { return Some(copy) };
    let pad = |n: u32| u64::from(n).div_ceil(32) * 32;
    let coefficients = (pad(w) * pad(h)).checked_mul(2 * u64::from(components.max(channels)))?;
    copy.checked_add(coefficients)
}

/// The bytes the decoder of JPEG `bytes` of `w` pixels a row holds for one row of MCUs: two bytes a
/// sample of each component and, when the components are sampled differently, the rows before and
/// after it and the enlarged rows. `None` without a frame that can be read.
fn jpeg_row_bytes(bytes: &[u8], w: u32) -> Option<u64> {
    let (_, frame) = jpeg_segments(bytes).find(|&(marker, _)| is_frame(marker))?;
    let factors = || frame.get(6..).unwrap_or_default().as_chunks::<3>().0.iter().map(|c| (u64::from(c[1] >> 4).max(1), u64::from(c[1] & 15).max(1)));
    let (h_max, v_max) = factors().fold((1, 1), |(h, v), c| (h.max(c.0), v.max(c.1)));
    let mcus = u64::from(w).div_ceil(8 * h_max);
    let upsampled = (h_max, v_max) != (1, 1);
    let samples = |(h, v): (u64, u64)| {
        let row = h * mcus * 8;
        let enlarged = (h_max / h) * (v_max / v);
        // One block row, then the two kept rows, the first enlarged row and the enlarged block
        // rows, which the decoder doubles for some samplings.
        row * v * 8 + if upsampled { row * (2 * v + v * enlarged + 16 * enlarged) } else { 0 }
    };
    let scratch = if upsampled { h_max * mcus * 64 } else { 0 };
    Some((factors().map(samples).sum::<u64>() + scratch) * 2)
}

/// Is this JPEG marker a start of frame?
fn is_frame(marker: u8) -> bool {
    matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf)
}

/// The bytes of the metadata segments of JPEG `bytes` the decoder copies while it reads the headers
/// and the markers between scans. Other segments are skipped without a copy.
fn jpeg_metadata_bytes(bytes: &[u8]) -> u64 {
    /// The marker and first bytes of each kind of segment it copies, and whether it keeps every
    /// one of them, rather than the last.
    const COPIED: [(u8, &[u8], bool); 7] = [
        (0xe1, b"Exif\0\0", false),
        (0xe1, b"http://ns.adobe.com/xap/1.0/\0", false), // brand-ok: XMP namespace
        (0xed, b"Photoshop 3.0\0", false),                // brand-ok: APP13 signature
        (0xe2, b"MPF\0", false),
        (0xe1, b"http://ns.adobe.com/xmp/extension/\0", true), // brand-ok: XMP namespace
        (0xe2, b"urn:iso:std:iso:ts:21496:-1\0", true),
        (0xe2, b"ICC_PROFILE\0", true),
    ];
    /// An entry in a list of the decoder's, whose old and new allocations are live while it grows.
    const ENTRY: u64 = 256;
    let mut held = [(0u64, 0u64); COPIED.len()];
    for (marker, data) in jpeg_segments_inner(bytes, true) {
        let kind = COPIED.iter().position(|(m, prefix, _)| *m == marker && data.starts_with(prefix));
        if let Some((total, longest)) = kind.and_then(|k| held.get_mut(k)) {
            let len = data.len() as u64 + ENTRY;
            *total += len;
            *longest = len.max(*longest);
        }
    }
    // Extended XMP is put together from its parts while those are held. A segment that replaces
    // an earlier one is copied before that one is dropped.
    let bytes = |(&(total, longest), &(marker, _, all)): (&(u64, u64), &(u8, &[u8], bool))| match (all, marker) {
        (true, 0xe1) => total * 2,
        (true, _) => total,
        (false, _) => total.min(longest * 2),
    };
    held.iter().zip(&COPIED).map(bytes).sum()
}

/// The frame component count when the decoder needs whole-image coefficient buffers:
/// progressive frames, or sequential frames whose first scan omits components.
fn coefficient_components(bytes: &[u8]) -> Option<u8> {
    let mut segments = jpeg_segments(bytes);
    let (marker, frame) = segments.find(|&(marker, _)| is_frame(marker))?;
    let components = *frame.get(5)?;
    if matches!(marker, 0xc2 | 0xc6 | 0xca | 0xce) {
        return Some(components);
    }
    let (_, scan) = segments.find(|(marker, _)| *marker == 0xda)?;
    (*scan.first()? < components).then_some(components)
}

/// Borrow JPEG marker payloads through the first scan header. Truncated and invalid segments
/// stop the iterator without reading pixel data or making a copy of the input.
fn jpeg_segments(bytes: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    jpeg_segments_inner(bytes, false)
}

/// With `through_scans`, also borrow metadata between scans. Stuffed bytes and restart
/// markers inside entropy data are skipped without treating them as metadata headers.
fn jpeg_segments_inner(bytes: &[u8], through_scans: bool) -> impl Iterator<Item = (u8, &[u8])> {
    let mut rest = bytes.get(2..).unwrap_or_default();
    let mut scan = false;
    std::iter::from_fn(move || {
        while scan {
            let at = rest.iter().position(|&b| b == 0xff)?;
            rest = rest.get(at + 1..)?;
            while rest.first() == Some(&0xff) {
                rest = rest.get(1..)?;
            }
            if matches!(*rest.first()?, 0 | 0xd0..=0xd7) {
                rest = rest.get(1..)?;
            } else {
                // Leave the final marker prefix for the ordinary segment reader.
                rest = bytes.get(bytes.len() - rest.len() - 1..)?;
                scan = false;
            }
        }
        // The decoder searches for the next marker after each payload, skipping both
        // inter-segment padding and repeated 0xff fill bytes.
        let at = rest.windows(2).position(|pair| pair[0] == 0xff && !matches!(pair[1], 0 | 0xff))?;
        rest = rest.get(at + 1..)?;
        let marker = *rest.first()?;
        if marker == 0xd9 {
            return None;
        }
        let len = usize::from(u16::from_be_bytes(rest.get(1..3)?.try_into().ok()?));
        if len < 2 {
            return None;
        }
        let data = rest.get(3..1usize.checked_add(len)?)?;
        scan = marker == 0xda && through_scans;
        rest = if marker == 0xda && !through_scans { &[] } else { rest.get(1usize.checked_add(len)?..)? };
        Some((marker, data))
    })
}

/// The pixels of `decoder`, with its format-specific `max_alloc` limit. PNG and JPEG need the
/// preflight reservations because they do not enforce this allocation limit; TIFF consumes it
/// for its private output and scratch.
fn decode_recode(mut decoder: impl ImageDecoder, max_alloc: u64) -> image::ImageResult<DynamicImage> {
    let mut codec_limits = limits();
    codec_limits.max_alloc = Some(max_alloc);
    decoder.set_limits(codec_limits)?;
    #[cfg(test)]
    TEST_RECODE_DECODES.with(|count| count.set(count.get() + 1));
    DynamicImage::from_decoder(decoder)
}

/// Image `bytes` decoded under its preflight reservations, initially or after a failed conversion.
fn reread_recode(bytes: &[u8], decoded_bytes: u64, codec_bytes: u64, codec_alloc: u64) -> image::ImageResult<DynamicImage> {
    #[cfg(test)]
    TEST_RECODE_CONSTRUCTS.with(|count| count.set(count.get() + 1));
    if bytes.starts_with(b"\x89PNG") {
        let mut codec_limits = limits();
        codec_limits.max_alloc = Some(codec_bytes);
        let decoder = image::codecs::png::PngDecoder::with_limits(Cursor::new(bytes), codec_limits)?;
        return decode_recode(decoder, decoded_bytes);
    }
    let mut reader = image_reader(bytes)?;
    let mut codec_limits = limits();
    // TIFF limits its private output and compressed chunks; decoded JPEG chunks bypass the limits.
    let max_alloc = match reader.format() {
        Some(ImageFormat::Jpeg) => decoded_bytes,
        Some(ImageFormat::Tiff) => {
            let insufficient = || image::ImageError::Limits(image::error::LimitError::from_kind(image::error::LimitErrorKind::InsufficientMemory));
            let (decoded, _) = vectorcraft_doc::cmyk::tiff_jpeg_chunk_bytes(bytes).ok_or_else(insufficient)?;
            let streamed = vectorcraft_doc::cmyk::tiff_uncompressed_chunk_bytes(bytes).ok_or_else(insufficient)?;
            if streamed > 0 && codec_alloc < decoded_bytes {
                return Err(insufficient());
            }
            // Uncompressed chunks stream into the private output without a chunk allocation, but
            // tiff checks their declared length against the intermediate limit after image reserves
            // that output. Allow the streamed bytes only after checking that the private output fits.
            codec_alloc.saturating_sub(decoded).saturating_add(streamed)
        }
        _ => codec_alloc,
    };
    codec_limits.max_alloc = Some(max_alloc);
    reader.limits(codec_limits);
    decode_recode(reader.into_decoder()?, max_alloc)
}

/// The alpha an opacity mask whose art is greyscale image `blob` alone gives the image of
/// `width` × `height` pixels it covers pixel for pixel: the mask's luminance, over black where the
/// mask image is transparent when it clips (`clip`), else over white. `None` when `blob` isn't
/// that many pixels or isn't grey (the luminance of colours is the soft mask's to work out).
pub(crate) fn mask_alpha(blob: &ImageBlob, width: u32, height: u32, clip: bool) -> Option<Vec<u8>> {
    if blob.is_cmyk() {
        return None;
    }
    // The size from the header first: a mask of another size, or too large to hold as RGBA, is
    // not decoded at all.
    let reader = image_reader(&blob.bytes).ok()?;
    if reader.into_dimensions().ok()? != (width, height) || u64::from(width) * u64::from(height) * 4 > MAX_DECODE {
        return None;
    }
    let img = decoded(&blob.bytes)?.into_rgba8();
    if img.dimensions() != (width, height) || !neutral(img.as_raw()) {
        return None;
    }
    let back = if clip { 0 } else { 255 };
    Some(img.pixels().map(|p| ((u32::from(p[0]) * u32::from(p[3]) + back * (255 - u32::from(p[3])) + 127) / 255) as u8).collect())
}

/// The alpha of each pixel of image `blob` (255 for an image without alpha), when it is `width` ×
/// `height` pixels. `None` for a CMYK image, another size, or one too large to hold as RGBA or
/// that can't be decoded; as in [`mask_alpha`], the size is read from the header first.
pub(crate) fn image_alpha(blob: &ImageBlob, width: u32, height: u32) -> Option<Vec<u8>> {
    if blob.is_cmyk() {
        return None;
    }
    let reader = image_reader(&blob.bytes).ok()?;
    if reader.into_dimensions().ok()? != (width, height) || u64::from(width) * u64::from(height) * 4 > MAX_DECODE {
        return None;
    }
    let img = decoded(&blob.bytes)?.into_rgba8();
    (img.dimensions() == (width, height)).then(|| img.pixels().map(|p| p[3]).collect())
}

/// Opaque colour `samples` (grey, RGB, or CMYK ink amounts, as `space` says) as a JPEG at
/// `quality`, tagged with ICC profile `icc` when given. CMYK JPEGs hold Adobe's inverted samples,
/// which the PDF writer's Decode array undoes.
fn to_jpeg(samples: &[u8], space: ImageColorspace, width: u32, height: u32, quality: u8, interpolate: bool, icc: Option<&[u8]>) -> Option<Image> {
    let mut out = Vec::new();
    write_jpeg(samples, space, (width, height), quality, icc, &mut out)?;
    Image::from_jpeg_with_icc(out.into(), icc.map(|i| i.to_vec().into()), interpolate).ok()
}

/// `samples` encoded as JPEG into `out`, as [`to_jpeg`] encodes them.
fn write_jpeg(samples: &[u8], space: ImageColorspace, (width, height): (u32, u32), quality: u8, icc: Option<&[u8]>, out: impl Write) -> Option<()> {
    match space {
        ImageColorspace::Cmyk => {
            let (w, h) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
            jpeg_encoder::Encoder::new(out, quality).encode(samples, w, h, jpeg_encoder::ColorType::Cmyk).ok()?;
        }
        ImageColorspace::Rgb | ImageColorspace::Luma => {
            let t = if space == ImageColorspace::Rgb { ExtendedColorType::Rgb8 } else { ExtendedColorType::L8 };
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(out, quality);
            if let Some(icc) = icc {
                image::ImageEncoder::set_icc_profile(&mut encoder, icc.to_vec()).ok()?;
            }
            encoder.encode(samples, width, height, t).ok()?;
        }
        ImageColorspace::DeviceN => return None,
    }
    Some(())
}

/// The compressed JPEG size is content-dependent. Reserve each new capacity before the
/// allocation, while the old capacity is still reserved in case reallocating copies it.
struct JpegBuffer<'a> {
    /// The JPEG data written so far.
    data: Vec<u8>,
    /// The image's budget.
    budget: &'a ImageBudget,
    /// The reservation of `data`'s capacity.
    allocation: Option<Reservation<'a>>,
    /// Set when the budget refused more room.
    refused: bool,
}

impl<'a> JpegBuffer<'a> {
    /// Room for `needed` bytes, reserved from the budget first; `None` when it can't be had.
    fn grow(&mut self, needed: usize) -> Option<()> {
        let budget: &'a ImageBudget = self.budget;
        let preferred = needed.max(self.data.capacity().saturating_mul(2)).max(64);
        let (capacity, reservation) = budget.reserve(preferred as u64).map(|r| (preferred, r)).or_else(|| {
            usize::try_from(budget.remaining.get()).ok().filter(|&n| n >= needed).and_then(|n| budget.reserve(n as u64).map(|r| (n, r)))
        })?;
        self.data.try_reserve_exact(capacity - self.data.len()).ok()?;
        self.allocation = Some(reservation);
        Some(())
    }
}

impl Write for JpegBuffer<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let needed = self.data.len().checked_add(bytes.len());
        let fits = needed.is_some_and(|n| n <= self.data.capacity() || self.grow(n).is_some());
        if !fits {
            self.refused = true;
            return Err(std::io::ErrorKind::OutOfMemory.into());
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// RGBA `rgba` written as a JPEG of `quality` (gray samples when `gray`, else CMYK when `convert`
/// gives them, else RGB), its compressed data held within `budget`. `Err` when the budget runs
/// out; `Ok(None)` when it can't be encoded.
fn budgeted_jpeg(
    rgba: &image::RgbaImage,
    gray: bool,
    quality: u8,
    interpolate: bool,
    convert: Option<&Pixels>,
    icc: Option<&[u8]>,
    budget: &ImageBudget,
) -> Result<Option<Image>, ()> {
    let (samples, space) = match convert.filter(|_| !gray).and_then(|p| p.cmyk(rgba)) {
        Some(cmyk) => (cmyk, ImageColorspace::Cmyk),
        None if gray => (rgba.pixels().map(|p| p[0]).collect(), ImageColorspace::Luma),
        None => (rgb_samples(rgba.as_raw().as_chunks::<4>().0), ImageColorspace::Rgb),
    };
    let icc = icc.filter(|icc| match space {
        ImageColorspace::Luma => valid_icc(icc, *b"GRAY"),
        ImageColorspace::Rgb => valid_icc(icc, *b"RGB "),
        _ => false,
    });
    let mut out = JpegBuffer { data: Vec::new(), budget, allocation: None, refused: false };
    let encoded = write_jpeg(&samples, space, rgba.dimensions(), quality, icc, &mut out);
    if out.refused {
        return Err(());
    }
    Ok(encoded.and_then(|()| Image::from_jpeg_with_icc(out.data.into(), icc.map(|i| i.to_vec().into()), interpolate).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_metadata_scanning_skips_entropy_escapes_and_truncated_segments() {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xda, 0, 2];
        // A stuffed prefix followed by an APP1-like byte and a restart are pixel data.
        jpeg.extend_from_slice(&[1, 0xff, 0, 0xe1, 0xff, 0xd0, 2, 0xff, 0xff, 0xe1, 0, 5, 10, 20, 30, 0xff, 0xd9]);
        let metadata =
            |bytes: &[u8]| jpeg_segments_inner(bytes, true).filter(|(marker, _)| *marker == 0xe1).map(|(_, data)| data.to_vec()).collect::<Vec<_>>();
        assert_eq!(metadata(&jpeg), [vec![10, 20, 30]]);
        assert!(!jpeg_segments(&jpeg).any(|(marker, _)| marker == 0xe1));
        jpeg.truncate(jpeg.len() - 3);
        assert!(metadata(&jpeg).is_empty());
    }

    #[test]
    fn recode_headers_read_large_jpeg_dimensions_and_stop_at_truncated_segments() {
        let jpeg = [0xff, 0xd8, 0xff, 0xff, 0xc0, 0, 11, 8, 0, 2, 0x80, 0, 1, 1, 0x11, 0, 0xff, 0xda];
        let header = recode_header(&jpeg).unwrap();
        assert!(header.dims.0 > 16384 && header.dims.1 == 2 && !header.color.has_color());
        assert!(!header.profile);
        for end in 0..16 {
            assert!(recode_header(&jpeg[..end]).is_none());
        }
        let mut invalid = jpeg;
        invalid[5..7].copy_from_slice(&[0, 1]);
        assert!(recode_header(&invalid).is_none());
        assert!(recode_header(b"not an image").is_none());
    }

    /// An RGB TIFF stored with a reduced copy as its first image is measured and written as the full
    /// image after it.
    #[test]
    fn a_tiff_after_a_reduced_copy_is_read_as_the_full_image() {
        let rgb = image::RgbImage::from_raw(2, 1, vec![1, 2, 3, 4, 5, 6]).unwrap();
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(rgb).write_to(&mut out, ImageFormat::Tiff).unwrap();
        let mut tiff = out.into_inner();
        assert!(tiff.starts_with(b"II"));
        // A directory at the end of the file, before the image's in the chain: a reduced copy of
        // one gray pixel, the byte at offset 8.
        if tiff.len() % 2 == 1 {
            tiff.push(0);
        }
        let copy = u32::try_from(tiff.len()).unwrap();
        let full: Vec<u8> = tiff.splice(4..8, copy.to_le_bytes()).collect();
        let entries = [
            (254u16, 4u16, 1u32),
            (256, 4, 1),
            (257, 4, 1),
            (258, 3, 8),
            (259, 3, 1),
            (262, 3, 1),
            (273, 4, 8),
            (277, 3, 1),
            (278, 4, 1),
            (279, 4, 1),
        ];
        tiff.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
        for (tag, kind, value) in entries {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(kind.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }
        tiff.extend(full);
        let first = ImageReader::new(Cursor::new(&tiff)).with_guessed_format().unwrap().into_dimensions().unwrap();
        assert_eq!(first, (1, 1), "the image decoder opens the copy");
        let header = recode_header(&tiff).unwrap();
        assert_eq!((header.dims, header.color), ((2, 1), image::ColorType::Rgb8));
        let read = reread_recode(&tiff, 6, 0, 1 << 20).unwrap();
        assert_eq!((read.width(), read.into_rgb8().into_raw()), (2, vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(image_alpha(&ImageBlob::new("image/tiff", tiff), 2, 1), Some(vec![255, 255]));
    }

    /// The profile and XMP of a GIF are measured without the decoder that puts them together: the
    /// header of a file cut short within them can still be read.
    #[test]
    fn gif_headers_are_read_without_a_decoder() {
        let mut gif = b"GIF89a\x09\0\x05\0\x80\0\0".to_vec(); // 9 × 5 pixels, a palette of two colors.
        gif.extend([0; 6]);
        gif.extend(b"\x21\xfe\x03abc\0"); // A comment.
        gif.extend(b"\x21\xff\x0bICCRGBG1012\x02ab\x01c\0");
        gif.extend(b"\x21\xff\x0bXMP DataXMP\x04abcd\0");
        gif.extend(b"\x21\xff\x0bICCRGBG1012\x01d\0");
        gif.extend(b"\x21\xff\x0bXMP DataXMP\x01e\0");
        let header = recode_header(&gif).unwrap();
        assert_eq!((header.dims, header.color, header.profile), ((9, 5), image::ColorType::Rgba8, true));
        assert_eq!((gif_extension_bytes(&gif, GIF_ICC), gif_extension_bytes(&gif, b"XMP DataXMP")), (5, 5));
        assert_eq!(header.codec_bytes(&gif), Some(30));
        assert!(ImageReader::new(Cursor::new(&gif)).with_guessed_format().unwrap().into_decoder().is_err());
        for end in 0..gif.len() {
            assert_eq!(recode_header(&gif[..end]).is_some(), end >= 10, "{end}");
        }
        assert!(!recode_header(&gif[..28]).unwrap().profile);
    }

    /// What a WebP decoder holds follows from its chunks: lossy planes and macroblocks, with raw or compressed
    /// alpha, the first frame and canvas of an animation, and lossless pixels.
    #[test]
    fn webp_decoder_storage_follows_the_chunks() {
        let webp = |chunks: &[(&[u8; 4], &[u8])]| {
            let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
            for (kind, data) in chunks {
                out.extend_from_slice(*kind);
                out.extend((data.len() as u32).to_le_bytes());
                out.extend_from_slice(data);
                out.extend(std::iter::repeat_n(0, data.len() % 2));
            }
            out
        };
        let at = |bytes: &[u8], alpha: bool| webp_decoder_bytes(bytes, (85, 35), alpha); // 100 × 50 with the block edges.
        assert_eq!(at(&webp(&[(b"VP8L", &[0; 9])]), false), Some(25_000));
        assert_eq!(at(&webp(&[(b"VP8L", &[0; 9])]), true), Some(5_000));
        assert_eq!(at(&webp(&[(b"VP8 ", &[0; 9])]), false), Some(9_402));
        assert_eq!(at(&webp(&[(b"ICCP", &[0; 3]), (b"ALPH", &[0]), (b"VP8 ", &[0; 9])]), true), Some(14_402));
        assert_eq!(at(&webp(&[(b"ALPH", &[1]), (b"VP8 ", &[0; 9])]), true), Some(39_402));
        let animated = webp(&[(b"ANIM", &[0; 6]), (b"ANMF", &[0; 40]), (b"XMP ", &[0; 100]), (b"ANMF", &[0; 80])]);
        assert_eq!(at(&animated, true), Some(85 * 35 * 4 + 16 * 16 * 4));
        for (kind, drawn, full, long) in [(b"VP8 ", 3, 26_900, 75_000), (b"VP8L", 4, 40_000, 40_000), (b"ALPH", 4, 40_000, 75_000)] {
            let mut frame = vec![0; 40];
            frame[16..20].copy_from_slice(kind);
            assert_eq!(at(&webp(&[(b"ANMF", &frame)]), true), Some(85 * 35 * 4 + 16 * 16 * drawn));
            frame[6] = 84;
            frame[9] = 34;
            assert_eq!(at(&webp(&[(b"ANMF", &frame)]), true), Some(full));
            frame.resize(20_000, 0);
            assert_eq!(at(&webp(&[(b"ANMF", &frame)]), true), Some(long));
        }
        assert_eq!(at(&webp(&[(b"ANMF", &[0; 6])]), true), Some(40_000));
        assert_eq!(webp_decoder_bytes(&[], (u32::MAX, u32::MAX), false), None);
        // A profile that the file cuts short is not read.
        let mut tagged = webp(&[(b"VP8X", &[0; 10]), (b"ICCP", &[7; 5])]);
        assert_eq!(profile_extraction_bytes(&tagged), Some(5));
        tagged.truncate(tagged.len() - 3);
        assert_eq!(profile_extraction_bytes(&tagged), None);
        // A profile longer than any that can be written is not read, and nothing is reserved for it.
        let longest = vec![7; MAX_ICC];
        assert_eq!(profile_extraction_bytes(&webp(&[(b"VP8X", &[0; 10]), (b"ICCP", &longest)])), Some(MAX_ICC as u64));
        let longer = vec![7; MAX_ICC + 1];
        assert_eq!(profile_extraction_bytes(&webp(&[(b"VP8X", &[0; 10]), (b"ICCP", &longer)])), None);
    }

    #[test]
    fn gif_profiles_longer_than_can_be_written_are_not_read() {
        // An ICC application extension of `blocks` of `len` bytes.
        let extension = |len: u8, blocks: usize| {
            let mut out = vec![0x21, 0xff, 11];
            out.extend_from_slice(GIF_ICC);
            for _ in 0..blocks {
                out.push(len);
                out.extend(std::iter::repeat_n(7, usize::from(len)));
            }
            out.push(0);
            out
        };
        // An 8 × 8 GIF without a palette, then those extensions.
        let gifs = |extensions: &[Vec<u8>]| b"GIF89a\x08\0\x08\0\0\0\0".iter().copied().chain(extensions.concat()).collect::<Vec<u8>>();
        let gif = |len: u8, blocks: usize| gifs(&[extension(len, blocks)]);
        assert_eq!(profile_extraction_bytes(&gif(200, 2)), Some(402));
        assert_eq!(gif_extension_sizes(&gif(200, 2), GIF_ICC), (402, 400));
        // The decoder keeps the last profile: an oversized one before it isn't what is read, but
        // the copy is still bounded by the longest extension.
        let over = MAX_ICC / 255 + 1;
        let (big, small) = (extension(255, over), extension(200, 2));
        assert_eq!(profile_extraction_bytes(&gifs(&[big.clone(), small.clone()])), Some(256 * over as u64));
        assert_eq!(profile_extraction_bytes(&gifs(&[small, big])), None);
        // One-byte blocks count twice the profile's length, and the profile itself is what is limited.
        let short_blocks = MAX_ICC / 2 + 1;
        assert_eq!(profile_extraction_bytes(&gif(1, short_blocks)), Some(2 * short_blocks as u64));
        assert!(over * 255 > MAX_ICC);
        assert_eq!(profile_extraction_bytes(&gif(255, over)), None);
        assert_eq!(profile_extraction_bytes(&gif(255, over - 1)), Some(256 * (over as u64 - 1)));
    }

    #[test]
    fn profile_conversion_copies_only_pixels_whose_layout_changes() {
        let floats = (ICC_RUN * 6 * size_of::<f32>()) as u64;
        let raster = |bpp: u64, alpha: bool, gray: bool| Raster { dims: (1000, 100), bpp, alpha, gray, opaque: !alpha };
        // RGBA and gray-alpha pixels at the output's depth are converted in their own buffer.
        for (input, deep) in
            [(raster(8, true, false), true), (raster(4, true, false), false), (raster(4, true, true), true), (raster(2, true, true), false)]
        {
            let (peak, output) = profile_peak(input, false, deep).unwrap();
            assert_eq!((peak, output.bpp), (input.bytes().unwrap() + floats, input.bpp));
        }
        // Pixels without alpha, and deeper ones, are copied into the converted layout first.
        for (input, deep, bpp) in [
            (raster(6, false, false), true, 8),
            (raster(3, false, false), false, 4),
            (raster(1, false, true), false, 2),
            (raster(16, true, false), true, 16),
        ] {
            let (peak, output) = profile_peak(input, false, deep).unwrap();
            assert_eq!(output.bpp, bpp);
            assert_eq!(peak, input.bytes().unwrap() + output.bytes().unwrap() + floats);
        }
        // Monochrome levels still keep a classification copy beside the converted pixels.
        let input = raster(2, true, true);
        assert!(raster_bytes(input.dims, 2).unwrap() > floats);
        assert_eq!(profile_peak(input, true, false).unwrap().0, input.bytes().unwrap() + raster_bytes(input.dims, 2).unwrap());
    }

    #[test]
    fn jpeg_buffer_growth_uses_the_available_capacity_and_releases_it() {
        let budget = ImageBudget { remaining: Cell::new(160) };
        {
            let mut out = JpegBuffer { data: Vec::new(), budget: &budget, allocation: None, refused: false };
            out.write_all(&[1; 64]).unwrap();
            out.write_all(&[2]).unwrap();
            let capacity = out.data.capacity();
            assert!(capacity > 65 && capacity < 128);
            out.write_all(&[3; 15]).unwrap();
            assert_eq!(out.data.capacity(), capacity);
            assert!(out.write_all(&[4; 81]).is_err());
            assert!(out.refused);
            assert_eq!(&out.data[..64], &[1; 64]);
        }
        assert_eq!(budget.remaining.get(), 160);
    }

    /// The darkness of an opaque colorized image with alpha, resampled, keeps the tint of the
    /// opaque pixels: the white under the clear pixels beside them doesn't lighten it, for a gray
    /// image and for a black-and-white one.
    #[test]
    fn darkness_sized_keeps_the_tint_beside_clear_pixels() {
        for (kind, tint) in [("gray", 128), ("mono", 255)] {
            for method in ["average", "bicubic", "subsample"] {
                let c: CompressionSettings = serde_json::from_value(serde_json::json!({kind: {"downsample": method}})).unwrap();
                let dark = [tint, 0].repeat(8);
                let alpha = [255, 0].repeat(8);
                let (w, h, dark, alpha) = darkness_sized(16, 1, dark, Some(alpha), (0.25, 0.25), &c).unwrap();
                let alpha = alpha.unwrap();
                assert!(w < 16 && (dark.len(), alpha.len()) == ((w * h) as usize, (w * h) as usize), "{kind} {method}: {w} × {h}");
                for (&d, &a) in dark.iter().zip(&alpha) {
                    assert!(a == 0 || d.abs_diff(tint) <= 1, "{kind} {method}: darkness {d} at alpha {a}");
                }
            }
        }
    }

    /// The inks of a CMYK image with alpha, resampled, keep the amounts of the opaque pixels: the
    /// inks under the clear pixels beside them don't thin them out.
    #[test]
    fn resampled_inks_keep_the_amounts_beside_clear_pixels() {
        let data = [[40, 80, 120, 160], [0, 0, 0, 0]].repeat(8).concat();
        let alpha = [255, 0].repeat(8);
        for method in ["average", "bicubic"] {
            let c: CompressionSettings = serde_json::from_value(serde_json::json!({"color": {"downsample": method}})).unwrap();
            let inks = Inks::new(16, 1, data.clone()).unwrap();
            let (inks, alpha) = resampled_inks(inks, Some(alpha.clone()), &rule(&c, Kind::Color), (4, 1)).unwrap();
            let alpha = alpha.unwrap();
            let m = |c: u8, a: u8| (u16::from(c) * u16::from(a) / 255) as u8;
            assert_eq!((inks.as_chunks::<4>().0.len(), alpha.len()), (4, 4), "{method}");
            for (p, &a) in inks.as_chunks::<4>().0.iter().zip(&alpha) {
                assert!(a > 0 && p.iter().zip([40, 80, 120, 160]).all(|(&c, want)| m(c, a).abs_diff(m(want, a)) <= 1), "{method}: {p:?} at {a}");
            }
        }
    }

    /// The plates of a separated image with alpha, resampled, keep the amounts of the opaque pixels too:
    /// its spot plate as its process inks.
    #[test]
    fn resampled_plates_keep_the_amounts_beside_clear_pixels() {
        let plate = |name: &str, amount| InkPlate { name: name.into(), cmyk: [0.0; 4], data: [amount, 0].repeat(8) };
        let image = Separated::new(16, 1, vec![plate("Cyan", 80), plate("Ink", 160)]).unwrap();
        let alpha = [255, 0].repeat(8);
        for method in ["average", "bicubic"] {
            let c: CompressionSettings = serde_json::from_value(serde_json::json!({"color": {"downsample": method}})).unwrap();
            let sized = plates_sized(&image, &[&image.plates[1]], Some(&alpha), (1.0, 1.0), &c).unwrap();
            let (alpha, inks) = (sized.alpha.unwrap(), sized.inks.as_chunks::<4>().0);
            let pixels = alpha.len();
            assert!((1..16).contains(&pixels) && (inks.len(), sized.spots[0].len()) == (pixels, pixels), "{method}: {pixels} pixels");
            let shown = |c: u8, a: u8| (u16::from(c) * u16::from(a) / 255) as u8;
            for ((ink, &spot), &a) in inks.iter().zip(&sized.spots[0]).zip(&alpha) {
                let amounts = [(ink[0], 80), (spot, 160)];
                assert!(a > 0 && amounts.iter().all(|&(c, want)| shown(c, a).abs_diff(shown(want, a)) <= 1), "{method}: {amounts:?} at {a}");
            }
        }
    }
}
