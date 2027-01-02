//! An image file's bytes as an image a document keeps: which files are images, the pixels and ICC
//! profile each is stored with, and the clipping path and plate timestamps its PNG or TIFF carries.

use std::borrow::Cow;

use super::psdread::SpotError;
use craft_geom::Affine;
use craft_image_codecs::Format as ImageFormat;
use vectorcraft_color::{Color, Paint, Swatch, cms};
use vectorcraft_doc::png_rows::{LARGE_IMAGE_BYTES, Samples, png_by_rows};
use vectorcraft_doc::source::Source;
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_render::effects::pixel::LoadedTexture;

use super::pcraftread::is_pcraft;
use super::ppi::pt_per_px;
use super::psdsource::PsdSource;
use super::{EngineError, Result, cut_short, in_order, jxlread, psdread};

/// Can [`raster_image`] read the pixels of `kind`, an image format craft-image-codecs tells?
pub(crate) fn reads_kind(kind: ImageFormat) -> bool {
    use ImageFormat as F;
    matches!(kind, F::Png | F::Jpeg | F::Gif | F::WebP | F::Tiff | F::Bmp | F::Tga | F::Pcx | F::Avif | F::Heif | F::Jxl | F::Jp2)
}

/// An image ready to embed. CMYK images use JPEG or TIFF; other images use browser-readable formats.
#[derive(Clone)]
pub struct RasterImage {
    /// Content key for `Document::images` (identical files share one blob).
    pub key: String,
    pub blob: ImageBlob,
    pub width: u32,
    pub height: u32,
    /// The resolution the file declares (see [`super::ppi::resolution`]).
    pub ppi: Option<(f64, f64)>,
    /// The clipping path its file draws it through, in the image's pixel space, with its fill rule:
    /// a DCS file's (nonzero, `cmd::place::dcs` of vectorcraft-engine), or a PSD or PSB file's (even-odd,
    /// [`psdread::clipping_path`]).
    pub clip: Option<(craft_geom::PathData, craft_geom::FillRule)>,
    /// What the image leaves out of its file, for Open, Place and the Links commands to warn of: a
    /// `.pcraft` document read as its reduced preview ([`super::pcraftread`]), unsupported spot
    /// channels or the ink plates of a Multichannel PSD or PSB file ([`psdread::MULTICHANNEL_NOTE`]),
    /// the ICC profile of a PSD or PSB file that can't be used ([`psdread::samples_profile`],
    /// [`psdread::ink_profile_note`]), the extra channels of a TIFF besides its alpha
    /// ([`vectorcraft_doc::cmyk::tiff_channels_left_out`]), the strips or tiles of a TIFF whose file is
    /// cut short, or the layer transparency of one past the limit ([`super::large_tiff::note`]), and that
    /// a PNG, JPEG or GIF file ([`super::cut_short`]), the merged image of a PSD or PSB file
    /// ([`psdread::MERGED_CUT_SHORT`]) or rows of that image ([`psdread::MERGED_ROWS_SHORT`]) end early.
    /// Also that the resolution of a JPEG XL file was not looked for in all of it.
    pub note: Option<String>,
    /// An image of RGB or CMYK samples whose file embeds an ICC profile that `blob`, written again
    /// from those samples, doesn't carry: it is damaged, or a profile of other colors
    /// ([`samples_png`], [`cmyk_written_again`]). `blob` has no profile then.
    pub icc_left_out: bool,
    /// The file stores RGB numbers and nothing that says which colors they are, and `blob` holds those
    /// numbers. The engine sets it for a file that a document places or links, where they are read in
    /// the document's RGB space. False also means the file was not checked.
    pub untagged: bool,
    /// What the object that shows the image gets as [`vectorcraft_doc::NodeExtras::embedded_profile`],
    /// as Color Settings' CMYK policy has it (the engine's `ImagePolicies` sets it). `None` when
    /// no policy was applied: an object that shows another image already keeps what it has.
    pub embedded_profile: Option<bool>,
    /// The file this image was read from is black-and-white or gray, including a palette of grays
    /// ([`super::freehand::is_gray`]), whatever pixels `blob` holds. The engine sets this for linked
    /// files and for bytes that replace an image. False also means the file was not checked.
    pub gray: bool,
    /// A document that takes the image in gets a spot swatch for each spot plate of `blob`
    /// ([`Self::swatch_plates`]). The plates of a DCS file (`cmd::place::dcs` of vectorcraft-engine) and
    /// of a PSD or PSB file have one. Those of another TIFF file have none.
    pub spot_swatches: bool,
}

impl RasterImage {
    /// The spot plates that become spot swatches of a document that takes the image in, each with its
    /// CMYK equivalent ([`Self::spot_swatches`]).
    pub fn swatch_plates(&self) -> Vec<(String, [f32; 4])> {
        if self.spot_swatches { self.blob.spot_plates() } else { vec![] }
    }
}

/// An error with the text of `e`.
pub fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}

/// The image's size and the bytes a pixel of it takes decoded, from its header
/// ([`vectorcraft_doc::decode::decoded_layout`]), for bytes in a format craft-image-codecs tells.
pub(super) fn header_layout(bytes: &[u8]) -> Option<(craft_image_codecs::Format, u32, u32, u64)> {
    let format = craft_image_codecs::detect(bytes)?;
    let (w, h, per_pixel) = vectorcraft_doc::decode::decoded_layout(bytes, format)?;
    Some((format, w, h, per_pixel))
}

pub use vectorcraft_doc::MAX_RASTER_ALLOC;
use vectorcraft_doc::{allowance_for_len, raster_allowance, too_large_to_draw};

/// What to say of encoded image `bytes` that need more than [`vectorcraft_render::image_allowance`] to decode,
/// counted as RGBA (4 bytes a pixel) or as the decoder gives them when that is more (its header
/// says so; the pixels aren't read): Open, Place and the Links panel say it ([`size_note`], #1479).
/// `None` for images within the allowance, and for bytes that aren't an image.
pub(crate) fn too_large_note(bytes: &[u8]) -> Option<String> {
    too_large_note_within(bytes, vectorcraft_render::image_allowance(bytes))
}

/// [`too_large_note`] of `bytes` that may take `allowance` bytes decoded.
fn too_large_note_within(bytes: &[u8], allowance: u64) -> Option<String> {
    if let Some((w, h)) = vectorcraft_doc::cmyk::oversized_tiff(bytes) {
        return Some(format!("an image of {w} × {h} pixels is too large to draw"));
    }
    let (format, w, h, per_pixel) = header_layout(bytes)?;
    // The allowance also counts the pixels as RGBA: an image of fewer than 4 bytes a pixel (gray,
    // gray with alpha, RGB) takes more than the decoder counts (#1717).
    let rgba_over = u64::from(w) * u64::from(h) > allowance / 4;
    let samples_over = (u64::from(w) * u64::from(h)).saturating_mul(per_pixel) > allowance;
    // The renderer can stream a non-interlaced PNG a row at a time when those buffers fit. Its
    // full decoded byte count can exceed the allowance even though drawing it at native size is
    // safe; use the renderer's decision for that case instead of warning from total_bytes alone.
    let png_streams_at_size = samples_over && format == craft_image_codecs::Format::Png && vectorcraft_render::reduced_size(bytes) == Some((w, h));
    (rgba_over || (samples_over && !png_streams_at_size)).then(|| too_large_to_draw(w, h, per_pixel, allowance))
}

/// What Open, Place and the Links panel say of encoded image `bytes`: that the image is shown at
/// reduced size when the renderer decodes it smaller ([`vectorcraft_render::reduced_size`]),
/// nothing when the renderer reads it at its own size a row at a time, or in tiles where it is
/// enlarged ([`vectorcraft_render::drawn_in_tiles`]), otherwise a note if the image exceeds the
/// allowance.
pub fn size_note(bytes: &[u8]) -> Option<String> {
    let Some(drawn) = vectorcraft_render::reduced_size(bytes) else { return too_large_note(bytes) };
    let (w, h) = vectorcraft_doc::header_size(bytes)?;
    (drawn != (w, h) && !vectorcraft_render::drawn_in_tiles(bytes)).then(|| format!("an image of {w} × {h} pixels is shown at reduced size"))
}

/// Whether `bytes` start as a file in a format [`raster_image`] reads, whether or not the rest of
/// it can be decoded.
pub fn is_raster_image(bytes: &[u8]) -> bool {
    super::pcraftread::is_pcraft(bytes)
        || psdread::is_psd(bytes)
        || jxlread::is_jxl(bytes)
        || super::jp2read::is_jpeg2000(bytes)
        || super::heifread::is_heif(bytes)
        || super::avifread::is_avif(bytes)
        || super::pxrread::is_pxr(bytes)
        || craft_image_codecs::detect(bytes).is_some()
        || super::tgaread::is_targa(bytes)
        || super::pcxread::is_pcx(bytes)
}

/// Decode an image's header (and, for formats stored as PNG, its pixels). CMYK TIFFs are kept as
/// they are, with their ink amounts ([`ImageBlob::cmyk`]), except that ones storing one plane per
/// ink are written again with their inks together ([`vectorcraft_doc::cmyk::stored_cmyk_tiff`]);
/// CMYK TIFFs with an alpha channel, which the decoder can't read, become RGBA through the CMYK
/// profile they embed or, without a usable one, the active color settings' CMYK, whichever of their
/// extra channels is the alpha ([`vectorcraft_doc::cmyk::extra_samples_tiff_image`]). Opaque CMYK
/// PSD/PSB merged images retain 8- or 16-bit inks and their CMYK ICC profile as TIFF, within the
/// allocation limit ([`psdread::decode_cmyk`]); other CMYK composites use the RGBA decoder's allocation
/// limit and convert as those TIFFs do. 8- and 16-bit gray and RGB ones keep the gray or RGB ICC
/// profile their file embeds, 32-bit RGB ones can carry one made from it, and 32-bit gray ones carry
/// none ([`psdread::decode_tagged`]).
/// 1-bit TIFFs compressed with CCITT Group 3 become 8-bit gray.
/// Grayscale TIFFs with 32-bit offsets and extra channels become 8-bit gray, with alpha when one of
/// those channels is the alpha, and keep the gray ICC profile their file embeds, whether they store
/// their channels together or one plane per channel. Gray BigTIFFs keep their gray samples and alpha
/// at their original depth.
/// A TIFF's extra channels besides its alpha are left out, with a [`RasterImage::note`].
/// BMP, Targa, PCX and Pixar files are read in order ([`in_order::image`]).
/// A PCX file is recognized by its header ([`super::pcxread::is_pcx`]) and read by
/// [`super::pcxread::decode`], which refuses an image past the allowance it is given before decoding.
/// A Pixar picture file is recognized by its magic number ([`super::pxrread::is_pxr`]) and read by
/// [`super::pxrread::decode`], which does the same.
/// A HEIC or HEIF file is recognized by its `ftyp` brands ([`super::heifread::is_heif`]) and read
/// by [`super::heifread::decode`], which does the same. Its RGB samples, and those of a JPEG 2000
/// file ([`super::jp2read::decode`]), keep their numbers and the RGB ICC profile they are in.
/// An AVIF file is recognized by its `ftyp` brands ([`super::avifread::is_avif`]) and read by
/// [`super::avifread::decode`], which does the same; its EXIF resolution sizes it.
/// A Targa file, which starts with no signature, is recognized by its header
/// ([`super::tgaread::is_targa`]) and becomes RGBA with the transparency it stores
/// ([`super::tgaread::fix_alpha`]). An image stored as PNG whose decoded samples, or whose pixels
/// as RGBA, need more than [`raster_allowance`] is refused as too large to draw, except that a gray or
/// RGB TIFF is then read a group of strips or rows of tiles at a time ([`super::large_tiff::image`]),
/// and a BMP, Targa, PCX or Pixar file a band of rows at a time ([`super::by_rows::image`]).
/// When the TIFF reader can recover part of the image, it leaves the missing strips or tiles empty
/// and reports a warning in [`RasterImage::note`].
/// A file whose reader needs the missing data, such as a Group 3 fax TIFF, returns an error.
/// A TIFF with more strips or tiles than the decoder can count
/// ([`vectorcraft_doc::cmyk::oversized_tiff`]) is refused as too large to draw. JPEG XL images are
/// read with [`jxlread`] and stored as PNG, with the ICC profile their colors are left in.
/// A PNG, JPEG, GIF, WebP or TIFF whose orientation ([`vectorcraft_doc::cmyk::exif_orientation`]) turns or flips it is
/// stored as it is shown, with its resolution's axes swapped when it turns a quarter; a CMYK JPEG
/// or TIFF keeps its inks at the 8 or 16 bits the file has, or at 16 bits when its samples are
/// deeper, and keeps its CMYK ICC profile as a CMYK TIFF
/// ([`vectorcraft_doc::cmyk::turned_cmyk`]). An image the decoder reads and that is stored as
/// PNG keeps its gray or RGB samples at 8 or 16 bits, and the gray or RGB ICC profile they are in;
/// other samples become 8-bit RGBA. A PSD/PSB composite's stored image keeps its imported
/// clipping path ([`image_clip`]), and a PNG or TIFF that keeps such a path (as Unembed writes
/// it) is read with that path. An opaque RGB TIFF can recover transparency from a single
/// Photoshop layer when that layer reproduces its stored composite over white.
/// A `.pcraft` document is read by [`super::pcraftread::image`].
pub fn raster_image(bytes: &[u8]) -> Result<RasterImage> {
    read_raster(bytes, None, u64::MAX)
}

/// [`raster_image`] of `file`. A PNG, JPEG, GIF, WebP or CMYK TIFF image that keeps its own bytes
/// shares `file` instead of copying it.
pub fn raster_image_shared(file: &std::sync::Arc<Vec<u8>>) -> Result<RasterImage> {
    read_raster(file, Some(file), u64::MAX)
}

/// [`raster_image`] of the file `source`. For a JPEG XL container on disk, the reader first scans box
/// headers for the resolution ([`super::ppi::jxl`]). It reads the codestream a piece at a time until the
/// first frame is loaded, and may read some bytes past that frame. Boxed JPEG 2000, HEIF and AVIF files on disk can be read in parts
/// ([`super::boxparts`]). A bare JPEG 2000 codestream, a HEIF or AVIF file with tables the reader
/// cannot interpret, and other files are read whole. [`raster_allowance`] uses the whole file size.
/// The caller calls [`Source::finish`] after the read, even if it fails.
pub fn raster_image_from(source: Source<'_>) -> Result<RasterImage> {
    let head = source.head();
    if matches!(source, Source::File(_)) {
        let allowance = allowance_for_len(usize::try_from(source.len()).unwrap_or(usize::MAX));
        if jxlread::is_jxl(head) {
            return jxl_image(source, allowance);
        }
        let parts = if super::jp2read::is_jpeg2000(head) {
            super::boxparts::jpeg2000(source)?
        } else if is_box_image(head) {
            super::boxparts::primary_image(source)?
        } else {
            None
        };
        if let Some(parts) = parts {
            return box_image(&parts, super::ppi::resolution(&parts), allowance);
        }
    }
    match source.whole()? {
        Source::Shared(file) => raster_image_shared(file),
        file => raster_image(file.head()),
    }
}

/// The note of a JPEG XL image whose resolution was not looked for in the whole file
/// ([`super::ppi::JxlResolution::unfinished`]).
pub(super) const JXL_RESOLUTION_NOTE: &str = "the JPEG XL file has too many boxes to look for its resolution, so the image is 72 ppi";

/// The JPEG XL image `source`, decoded within `allowance` bytes.
fn jxl_image(source: Source<'_>, allowance: u64) -> Result<RasterImage> {
    let found = super::ppi::jxl(source)?;
    let (img, icc, orientation) = jxlread::decode_source(source, allowance)?;
    let mut img = as_png(img, icc, jxlread::oriented_resolution(found.ppi, orientation))?;
    img.note = found.unfinished.then(|| JXL_RESOLUTION_NOTE.into());
    Ok(img)
}

/// Whether `bytes` start as a file that [`box_image`] reads.
fn is_box_image(bytes: &[u8]) -> bool {
    super::jp2read::is_jpeg2000(bytes) || super::heifread::is_heif(bytes) || super::avifread::is_avif(bytes)
}

/// The JPEG 2000, HEIF or AVIF image `bytes`, of resolution `ppi`, decoded within `allowance` bytes.
fn box_image(bytes: &[u8], ppi: Option<(f64, f64)>, allowance: u64) -> Result<RasterImage> {
    if super::jp2read::is_jpeg2000(bytes) {
        let (img, icc) = super::jp2read::decode(bytes, allowance).map_err(err)?;
        return samples_png(img.into(), icc, ppi);
    }
    if super::heifread::is_heif(bytes) {
        // The EXIF resolution describes the stored pixels; a quarter turn swaps its axes.
        let ppi = ppi.map(|(x, y)| if super::heifread::quarter_turned(bytes) { (y, x) } else { (x, y) });
        let (img, icc) = super::heifread::decode(bytes, allowance).map_err(err)?;
        return samples_png(img.into(), icc, ppi);
    }
    // The resolution is read from the EXIF item the decoder finds, with the container's turn.
    let (img, avif_ppi) = super::avifread::decode(bytes, allowance).map_err(err)?;
    as_png(img, None, avif_ppi)
}

/// [`raster_image`] of `bytes`, which `shared` holds when the image may keep them without a copy,
/// read within `most` bytes when [`raster_allowance`] is more.
pub(super) fn read_raster(bytes: &[u8], shared: Option<&std::sync::Arc<Vec<u8>>>, most: u64) -> Result<RasterImage> {
    let mut img = decode_raster(bytes, shared, most)?;
    if img.note.is_none() {
        img.note = cut_short::note(bytes).map(str::to_string).or_else(|| tiff_channels_note(bytes));
    }
    Ok(img)
}

/// Does `note` ([`RasterImage::note`]) say that part of the picture is missing or was left out, so that
/// writing the document over the file loses it?
pub fn is_loss(note: &str) -> bool {
    [
        cut_short::PNG,
        cut_short::JPEG,
        cut_short::GIF,
        psdread::MERGED_CUT_SHORT,
        psdread::MERGED_ROWS_SHORT,
        super::large_tiff::CUT_SHORT,
        super::large_tiff::LAYERS_LEFT_OUT,
        TIFF_CHANNEL,
        TIFF_CHANNELS,
    ]
    .iter()
    .any(|part| note.contains(part))
}

/// The note of a TIFF with one extra channel, and the end of that of one with more.
const TIFF_CHANNEL: &str = "an extra channel of this TIFF image isn't shown";
const TIFF_CHANNELS: &str = " extra channels of this TIFF image aren't shown";

/// Describe the extra channels left out of a TIFF.
pub(super) fn tiff_channels_note(bytes: &[u8]) -> Option<String> {
    match vectorcraft_doc::cmyk::tiff_channels_left_out(bytes) {
        0 => None,
        1 => Some(TIFF_CHANNEL.into()),
        n => Some(format!("{n}{TIFF_CHANNELS}")),
    }
}

/// Decode the image and attach any notes from its decoder.
fn decode_raster(bytes: &[u8], shared: Option<&std::sync::Arc<Vec<u8>>>, most: u64) -> Result<RasterImage> {
    if super::pcraftread::is_pcraft(bytes) {
        return super::pcraftread::image(bytes);
    }
    if psdread::is_psd(bytes) {
        return psd_image_within(&bytes.into(), most);
    }
    let allowance = raster_allowance(bytes).min(most);
    if jxlread::is_jxl(bytes) {
        return jxl_image(Source::Borrowed(bytes), allowance);
    }
    let ppi = super::ppi::resolution(bytes);
    if let Some((w, h)) = vectorcraft_doc::cmyk::oversized_tiff(bytes) {
        return Err(err(format!("an image of {w} × {h} pixels is too large to draw")));
    }
    if is_box_image(bytes) {
        return box_image(bytes, ppi, allowance);
    }
    if let Some(kind) = in_order::Kind::of(bytes) {
        return in_order::read(kind, Source::Borrowed(bytes), most);
    }
    let kind = craft_image_codecs::detect(bytes).ok_or_else(|| err("not an image VectorCraft reads (see document.formats)"))?;
    if !reads_kind(kind) {
        return Err(err(format!("{kind:?} images can't be opened (see document.formats)")));
    }
    use ImageFormat as F;
    // A photo whose EXIF orientation turns or flips it (a camera held upright) is stored as it is
    // seen, so it places the way it was taken (#4284); the others keep their own bytes.
    let orientation = raster_orientation(bytes, kind);
    let turned = orientation.is_some();
    // The resolution describes the stored pixels; a quarter turn swaps its axes.
    let quarter = orientation.is_some_and(|o| o.to_exif() >= 5);
    let shown_ppi = ppi.map(|(x, y)| if quarter { (y, x) } else { (x, y) });
    if let Some(orientation) = orientation.filter(|_| matches!(kind, F::Jpeg | F::Tiff))
        && let Some((tiff, size)) = vectorcraft_doc::cmyk::turned_cmyk(bytes, orientation, shown_ppi).map_err(err)?
    {
        return Ok(cmyk_written_again(stored(tiff, "image/tiff", size, shown_ppi)?, bytes));
    }
    let kept = match kind {
        _ if turned => None,
        F::Png | F::Jpeg | F::Gif | F::WebP => Some(shared.cloned().unwrap_or_else(|| bytes.to_vec().into())),
        F::Tiff => match (vectorcraft_doc::cmyk::kept_cmyk_tiff(bytes, ppi).map_err(err)?, shared) {
            (Some(Cow::Borrowed(_)), Some(shared)) => Some(shared.clone()),
            (Some(Cow::Borrowed(same)), None) => Some(vectorcraft_doc::cmyk::copied(same).map_err(err)?.into()),
            (Some(Cow::Owned(written)), _) => Some(written.into()),
            (None, _) => None,
        },
        _ => None,
    };
    vectorcraft_doc::cancel::check()?;
    if let Some(kept) = kept {
        let size = vectorcraft_doc::header_size(bytes).ok_or_else(|| err("the image's size can't be read"))?;
        let img = stored(kept, kind.mime_type(), size, ppi)?;
        // A TIFF kept here is a CMYK one.
        return Ok(if kind == F::Tiff { cmyk_written_again(img, bytes) } else { img });
    }
    // An image read for its pixels, within `most`, has to be whole.
    if kind == F::Tiff
        && most == u64::MAX
        && past_one_part(bytes, allowance)
        && let Some(img) = super::large_tiff::image(bytes, orientation, shown_ppi, allowance)?
    {
        return Ok(img);
    }
    let extra_samples = || vectorcraft_doc::cmyk::extra_samples_tiff_image(bytes, most);
    // The ICC profile of the samples as they are read: that of gray samples with extra channels, or
    // of those the image decoder reads. The other readers give sRGB pixels. Only the image decoder
    // reads a file that is cut short.
    let (mut icc, mut cut_short) = (None, false);
    let mut img = match (kind == F::Tiff).then(extra_samples).transpose().map_err(err)?.flatten() {
        Some((img, profile)) => {
            icc = profile;
            img
        }
        None => match (kind == F::Tiff).then(|| vectorcraft_doc::cmyk::group3_tiff_gray_within(bytes, most)).flatten() {
            Some(read) => image::DynamicImage::ImageLuma8(read.map_err(err)?),
            None => {
                // The allowance counts the decoded samples and the RGBA pixels they become (#1717).
                let (w, h, per_pixel) = vectorcraft_doc::decode::decoded_layout(bytes, kind).ok_or_else(|| err("the image's size can't be read"))?;
                let pixels = u64::from(w) * u64::from(h);
                if pixels.saturating_mul(per_pixel.max(4)) > allowance {
                    return Err(err(too_large_to_draw(w, h, per_pixel, allowance)));
                }
                let (img, profile) = if kind == F::Tiff {
                    let tiff = vectorcraft_doc::decode::decode_tiff_with_photoshop_layers(bytes, allowance).map_err(err)?;
                    cut_short = tiff.cut_short;
                    let (img, profile) = tiff.image;
                    let restored = match (&img, tiff.photoshop.as_ref()) {
                        (image::DynamicImage::ImageRgb8(flat), Some(photoshop)) => {
                            psdread::tiff_layer_transparency(flat, &photoshop.layers, photoshop.image_resources.as_deref(), allowance)
                        }
                        _ => None,
                    };
                    (restored.map_or(img, image::DynamicImage::ImageRgba8), profile)
                } else {
                    vectorcraft_doc::decode::decode_image(kind, bytes, allowance).map_err(err)?
                };
                // A profile the decoder can't read leaves the image without one.
                icc = if kind == F::Tiff { tiff_profile(bytes, profile) } else { profile };
                img
            }
        },
    };
    img.apply_orientation(orientation.unwrap_or(image::metadata::Orientation::NoTransforms));
    use image::DynamicImage as D;
    let img = match img {
        D::ImageLuma8(_) | D::ImageLumaA8(_) | D::ImageRgb8(_) | D::ImageRgba8(_) => img,
        D::ImageLuma16(_) | D::ImageLumaA16(_) | D::ImageRgb16(_) | D::ImageRgba16(_) => img,
        other => D::ImageRgba8(other.into_rgba8()),
    };
    Ok(RasterImage { note: super::large_tiff::note(bytes, cut_short, false), ..samples_png(img, icc, shown_ppi)? })
}

/// Does TIFF `bytes` hold an image that takes more than `allowance` bytes, as decoded or as RGBA, and
/// that may be read in parts ([`vectorcraft_doc::reads_in_parts`])?
fn past_one_part(bytes: &[u8], allowance: u64) -> bool {
    header_layout(bytes).is_some_and(|(_, w, h, per_pixel)| {
        let pixels = u64::from(w) * u64::from(h);
        pixels.saturating_mul(per_pixel.max(4)) > allowance && vectorcraft_doc::reads_in_parts(bytes, pixels)
    })
}

/// Returns the ICC profile for the page shown from TIFF `bytes`. For the first page of a classic TIFF,
/// the TIFF reader supplies the profile. If it cannot read an ICC profile for that page, the result
/// is `None` even if `decoded` contains a profile. The result is `decoded` for a BigTIFF, a later page,
/// or a file whose first directory cannot be read.
pub(super) fn tiff_profile(bytes: &[u8], decoded: Option<Vec<u8>>) -> Option<Vec<u8>> {
    let classic = bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*");
    let first_page = classic && craft_image_codecs::tiff_default_page(bytes).is_ok_and(|page| page.index == 0);
    if first_page { vectorcraft_doc::cmyk::tiff_icc_profile(bytes) } else { decoded }
}

/// [`as_png`] of `img`, leaving out an ICC profile `icc` its PNG can't carry ([`png_takes_icc`],
/// [`RasterImage::icc_left_out`]).
pub fn samples_png(img: image::DynamicImage, icc: Option<Vec<u8>>, ppi: Option<(f64, f64)>) -> Result<RasterImage> {
    let icc = icc.filter(|icc| !icc.is_empty());
    let icc_left_out = img.color().has_color() && icc.as_ref().is_some_and(|icc| !png_takes_icc(&img, icc));
    let icc = icc.filter(|icc| png_takes_icc(&img, icc));
    Ok(RasterImage { icc_left_out, ..as_png(img, icc, ppi)? })
}

/// `img`, made from CMYK JPEG or TIFF `file`, noting whether it leaves out the ICC profile the file
/// embeds ([`RasterImage::icc_left_out`]).
fn cmyk_written_again(img: RasterImage, file: &[u8]) -> RasterImage {
    let embedded = || {
        let jpeg = file.starts_with(&[0xFF, 0xD8]);
        if jpeg { craft_image_codecs::jpeg_inks::jpeg_icc_profile(file) } else { vectorcraft_doc::cmyk::tiff_icc_profile(file) }
    };
    let icc_left_out = img.blob.icc_of_cmyk_image().is_none() && embedded().is_some_and(|icc| !icc.is_empty());
    RasterImage { icc_left_out, ..img }
}

/// Can a PNG of `img`'s samples carry ICC profile `icc`? Its color space must be the samples':
/// `GRAY` for gray samples, `RGB ` for RGB ones.
fn png_takes_icc(img: &image::DynamicImage, icc: &[u8]) -> bool {
    let want = if img.color().has_color() { *b"RGB " } else { *b"GRAY" };
    vectorcraft_doc::cmyk::icc_color_space(icc) == Some(want)
}

/// `img` stored as a PNG that keeps the file's resolution and carries `icc`, the ICC profile its
/// colors are in. `img` has samples a PNG holds: 8 or 16 bits of gray or RGB, with or without alpha.
pub fn as_png(img: impl Into<image::DynamicImage>, icc: Option<Vec<u8>>, ppi: Option<(f64, f64)>) -> Result<RasterImage> {
    let img: image::DynamicImage = img.into();
    if let Some(samples) = large_samples(&img) {
        let size = (img.width(), img.height());
        let png = png_by_rows(samples, icc).map_err(err)?;
        // The samples go before the PNG is put together.
        drop(img);
        return stored(png.into_file(ppi).map_err(err)?, "image/png", size, ppi);
    }
    png_at_once(&img, icc, ppi)
}

/// [`as_png`] of sRGB colors `img` without an ICC profile, in a PNG that names sRGB as their space with an `sRGB` chunk
/// ([`vectorcraft_doc::named_space::named_rgb_space`]).
pub(crate) fn as_srgb_png(img: impl Into<image::DynamicImage>, ppi: Option<(f64, f64)>) -> Result<RasterImage> {
    /// The signature and the `IHDR` chunk that every PNG starts with take this many bytes.
    const HEADER_LEN: usize = 33;
    /// The length of the chunk's data, its type, the perceptual rendering intent and the CRC.
    const SRGB_CHUNK: [u8; 13] = *b"\0\0\0\x01sRGB\0\xAE\xCE\x1C\xE9";

    let RasterImage { blob, width, height, .. } = as_png(img, None, ppi)?;
    let mut png = std::sync::Arc::unwrap_or_clone(blob.bytes);
    // A large PNG fills its memory exactly, and there can be no room for a second one.
    png.try_reserve_exact(SRGB_CHUNK.len()).map_err(err)?;
    drop(png.splice(HEADER_LEN..HEADER_LEN, SRGB_CHUNK));
    stored(png, "image/png", (width, height), ppi)
}

/// [`as_png`] with the pixels written in one piece, whatever the size of `img`.
fn png_at_once(img: &image::DynamicImage, icc: Option<Vec<u8>>, ppi: Option<(f64, f64)>) -> Result<RasterImage> {
    use image::ImageEncoder as _;
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc).map_err(err)?;
    }
    img.write_with_encoder(encoder).map_err(err)?;
    let png = match ppi {
        Some(r) => super::ppi::with_png_resolution(&png, r),
        None => png,
    };
    stored(png, "image/png", (img.width(), img.height()), ppi)
}

/// The samples of `img` when it is large enough to be written a band of rows at a time
/// ([`png_by_rows`]) and has samples a PNG holds.
fn large_samples(img: &image::DynamicImage) -> Option<Samples<'_>> {
    use craft_image_codecs::{ChannelLayout as L, SampleType as S};
    use image::DynamicImage as D;
    let (layout, sample) = match img {
        D::ImageLuma8(_) => (L::Gray, S::U8),
        D::ImageLumaA8(_) => (L::GrayA, S::U8),
        D::ImageRgb8(_) => (L::Rgb, S::U8),
        D::ImageRgba8(_) => (L::Rgba, S::U8),
        D::ImageLuma16(_) => (L::Gray, S::U16),
        D::ImageLumaA16(_) => (L::GrayA, S::U16),
        D::ImageRgb16(_) => (L::Rgb, S::U16),
        D::ImageRgba16(_) => (L::Rgba, S::U16),
        _ => return None,
    };
    let data = img.as_bytes();
    (data.len() >= LARGE_IMAGE_BYTES).then(|| Samples { width: img.width(), height: img.height(), layout, sample, data })
}

/// Decoded pixels `img` stored as a PNG, without a resolution or an ICC profile. An image whose
/// pixels as RGBA need more than [`vectorcraft_doc::max_raster_alloc`] is refused as too large to
/// draw.
pub fn pixels_png(img: &image::DynamicImage) -> Result<RasterImage> {
    let (w, h) = (img.width(), img.height());
    let max = vectorcraft_doc::max_raster_alloc();
    if u64::from(w) * u64::from(h) * 4 > max {
        return Err(err(too_large_to_draw(w, h, 4, max)));
    }
    // The buffer of decoded pixels can be longer than the pixels it holds, which the encoder refuses
    // by a panic.
    let padded = img.as_rgba8().and_then(|p| {
        let len = w as usize * h as usize * 4;
        p.as_raw().get(..len).filter(|_| p.as_raw().len() > len)
    });
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    match padded {
        Some(pixels) => image::ImageEncoder::write_image(encoder, pixels, w, h, image::ExtendedColorType::Rgba8),
        None => img.write_with_encoder(encoder),
    }
    .map_err(err)?;
    stored(png, "image/png", (w, h), None)
}

/// Effect › Distort › Glass › Load Texture…: encoded image `bytes`, in any format [`raster_image`]
/// reads, as the `textureImage` Glass stores ([`LoadedTexture::to_stored`]). The pixels are decoded
/// within [`MAX_RASTER_ALLOC`], counted as RGBA, as the effect decodes them (#1717). A texture has
/// no profile: gray and RGB samples are converted to sRGB from the one the image embeds, and a CMYK
/// image is converted with the active color settings.
pub fn texture_image(bytes: &[u8]) -> Result<String> {
    if let Some(note) = too_large_note_within(bytes, MAX_RASTER_ALLOC) {
        return Err(err(note));
    }
    let RasterImage { blob, width, height, .. } = read_raster(bytes, None, MAX_RASTER_ALLOC)?;
    // The allowance counts the pixels as RGBA: a gray image takes four times its file's samples (#1717).
    if u64::from(width) * u64::from(height) * 4 > MAX_RASTER_ALLOC {
        return Err(err(too_large_to_draw(width, height, 4, MAX_RASTER_ALLOC)));
    }
    let texture = match blob.try_cmyk().map_err(err)? {
        Some(inks) => {
            let cms = vectorcraft_color::cms::active();
            let rgba: Vec<u8> = (inks.data.as_chunks::<4>().0.iter())
                .flat_map(|c| {
                    let rgb = cms.cmyk_to_srgb(c.map(|v| f32::from(v) / 255.0), false);
                    let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                    [r, g, b, 255]
                })
                .collect();
            LoadedTexture::from_rgba(inks.width, inks.height, &rgba)
        }
        None => {
            let kind = craft_image_codecs::detect(&blob.bytes).ok_or_else(|| err("the image can't be read as a texture"))?;
            let (img, icc) = vectorcraft_doc::decode::decode_image(kind, &blob.bytes, MAX_RASTER_ALLOC).map_err(err)?;
            let img = vectorcraft_doc::source_icc::in_srgb(img, icc.as_deref()).into_rgba8();
            LoadedTexture::from_rgba(img.width(), img.height(), img.as_raw())
        }
    };
    texture.and_then(|t| t.to_stored()).ok_or_else(|| err("the image can't be read as a texture"))
}

/// An image's encoded `bytes`, `width` × `height` pixels, ready to embed, with the clipping path a
/// PNG or TIFF made from a PSD or PSB file keeps ([`image_clip`]).
pub fn stored(
    bytes: impl Into<std::sync::Arc<Vec<u8>>>,
    mime: &'static str,
    (width, height): (u32, u32),
    ppi: Option<(f64, f64)>,
) -> Result<RasterImage> {
    if width == 0 || height == 0 {
        return Err(err("the image is empty"));
    }
    let blob = ImageBlob { bytes: bytes.into(), ..ImageBlob::new(mime, Vec::new()) };
    let clip = image_clip(&blob).map(|path| (path, craft_geom::FillRule::EvenOdd));
    Ok(RasterImage {
        key: blob.content_key(),
        // A TIFF file that Unembed wrote from a PSD or PSB file's image.
        spot_swatches: blob.is_psd_separated(),
        blob,
        width,
        height,
        ppi,
        clip,
        note: None,
        icc_left_out: false,
        untagged: false,
        embedded_profile: None,
        gray: false,
    })
}

/// The keyword of the PNG text chunk holding the clipping path of the file a PNG was made from
/// ([`png_with_clip`]).
pub const CLIP_KEYWORD: &str = vectorcraft_doc::cmyk::CLIP_KEYWORD;

/// Longest clipping path a PNG keeps (bytes of its JSON).
pub const MAX_PNG_CLIP: usize = 16 << 20;

/// `img`, a PNG made from a PSD or PSB file, with `clip`, the clipping path that file names in the
/// image's pixel space (even-odd): the image keeps it, and its PNG keeps it in a text chunk, so the
/// Links commands know a clip group of that path as the file's ([`png_clip`]). A path whose JSON is
/// longer than [`MAX_PNG_CLIP`] is left out, and the image comes in unclipped.
pub fn png_with_clip(mut img: RasterImage, clip: Option<craft_geom::PathData>) -> RasterImage {
    let Some(clip) = clip else { return img };
    let Some(json) = serde_json::to_string(&clip).ok().filter(|j| j.len() <= MAX_PNG_CLIP) else { return img };
    let png = vectorcraft_render::encode::png::with_text(img.blob.bytes.to_vec(), &[(CLIP_KEYWORD, json.into())]);
    img.blob = ImageBlob::new("image/png", png);
    img.key = img.blob.content_key();
    img.clip = Some((clip, craft_geom::FillRule::EvenOdd));
    img
}

/// The clipping path a PNG made from a PSD or PSB file keeps ([`png_with_clip`]), in its pixel
/// space; `None` for other images, and for a text chunk longer than [`MAX_PNG_CLIP`] or a path
/// past [`craft_geom::path::MAX_READ_ANCHORS`]. Reads only the chunks before the image data.
pub(crate) fn png_clip(png: &[u8]) -> Option<craft_geom::PathData> {
    png_text_clip(png, CLIP_KEYWORD)
}

/// The keyword of the PNG text chunk in which a linked DCS image's preview keeps the clipping path
/// of its file ([`preview_with_clip`]), drawn under the nonzero rule. Place and Open do not read it.
const DCS_CLIP_KEYWORD: &str = "VectorCraft DCS clip";

/// The clipping path a linked DCS image's preview keeps ([`preview_with_clip`]), in the file's
/// pixel space, while `blob` is that preview; `None` for other images, and past the limits
/// [`png_clip`] reads within.
pub fn preview_dcs_clip(blob: &ImageBlob) -> Option<craft_geom::PathData> {
    (blob.is_proxy() && blob.mime == "image/png").then(|| png_text_clip(&blob.bytes, DCS_CLIP_KEYWORD)).flatten()
}

/// The clipping path in PNG `png`'s text chunk of `keyword`, as [`png_clip`] reads it.
fn png_text_clip(png: &[u8], keyword: &str) -> Option<craft_geom::PathData> {
    let json = png_text(png, keyword).filter(|json| json.len() <= MAX_PNG_CLIP)?;
    craft_geom::path::with_anchor_budget(craft_geom::path::MAX_READ_ANCHORS, || serde_json::from_slice(json).ok())
}

fn png_text<'a>(png: &'a [u8], keyword: &str) -> Option<&'a [u8]> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let keyword = [keyword.as_bytes(), &[0]].concat();
    super::ppi::png_chunks(png)
        .take_while(|(ty, _)| *ty != b"IDAT")
        .find_map(|(ty, data)| data.strip_prefix(keyword.as_slice()).filter(|_| ty == b"tEXt"))
}

/// The sidecar timestamps recorded in a DCS preview, in TIFF plate-file order. They allow a later
/// copy to be checked against the original image key even when the filesystem timestamps differ.
const DCS_STAMPS_KEYWORD: &str = "VectorCraft DCS plate timestamps";

const DCS_KEY_KEYWORD: &str = "VectorCraft DCS image key";

/// Marks the preview of an image with the spot plates of a PSD or PSB file.
/// The text after the keyword does not matter.
const SPOT_PLATES_KEYWORD: &str = "VectorCraft spot plates";

/// Whether the image that the preview `png` was kept for had the spot plates of its PSD or PSB file
/// ([`preview_with_metadata`]). A preview that an earlier version of the app saved doesn't tell.
pub fn preview_had_spot_plates(png: &[u8]) -> bool {
    png_text(png, SPOT_PLATES_KEYWORD).is_some()
}

/// Distinguish a legacy preview from one with unreadable plate identity metadata.
pub fn has_dcs_identity(png: &[u8]) -> bool {
    png_text(png, DCS_KEY_KEYWORD).is_some() || png_text(png, DCS_STAMPS_KEYWORD).is_some()
}

/// A pasted DCS image's full TIFF key after plate renames, independent of its resource name.
pub fn preview_dcs_key(png: &[u8]) -> Option<&str> {
    let key = std::str::from_utf8(png_text(png, DCS_KEY_KEYWORD)?).ok()?;
    (key.len() == 19 && key.strip_prefix("img")?.bytes().all(|b| b.is_ascii_hexdigit())).then_some(key)
}

/// `blob` with its content key and the times of its plate files written into its preview's PNG.
/// A `blob` without a preview, or whose preview has that key already, stays as it is.
pub fn preview_with_dcs_key(mut blob: ImageBlob) -> ImageBlob {
    if let Some(proxy) = &blob.proxy {
        let key = blob.content_key();
        if preview_dcs_key(proxy) != Some(key.as_str()) {
            let mut entries = vec![(DCS_KEY_KEYWORD, key.into())];
            entries.extend(dcs_stamp_text(&blob));
            blob.proxy = Some(std::sync::Arc::new(vectorcraft_render::encode::png::with_text(proxy.to_vec(), &entries)));
        }
    }
    blob
}

fn dcs_stamp_text(blob: &ImageBlob) -> Option<(&'static str, std::borrow::Cow<'static, str>)> {
    let stamps: Vec<_> = blob.plate_files().into_iter().map(|f| f.modified).collect();
    if stamps.is_empty() {
        return None;
    }
    Some((DCS_STAMPS_KEYWORD, serde_json::to_string(&stamps).ok()?.into()))
}

/// The times of its plate files that a DCS image's preview carries.
pub fn preview_dcs_stamps(png: &[u8]) -> Option<Vec<u64>> {
    let text = png_text(png, DCS_STAMPS_KEYWORD).filter(|text| text.len() <= 8192)?;
    serde_json::from_slice(text).ok()
}

/// The imported clipping-path marker in a stored PNG or CMYK TIFF, within the path budget.
pub fn image_clip(blob: &ImageBlob) -> Option<craft_geom::PathData> {
    if blob.mime == "image/png" {
        return png_clip(&blob.bytes);
    }
    if blob.is_psd_separated() {
        return blob.separated_clip();
    }
    if blob.mime != "image/tiff" {
        return None;
    }
    use tiff::tags::{Tag, Type, ValueBuffer};
    let mut d = tiff::decoder::Decoder::new(vectorcraft_doc::cmyk::shown_image(&blob.bytes)?).ok()?;
    let mut ifd = d.image_ifd();
    let entry = ifd.find_entry(Tag::ImageDescription)?;
    if entry.field_type() != Type::ASCII || entry.count() > (MAX_PNG_CLIP + CLIP_KEYWORD.len() + 2) as u64 {
        return None;
    }
    let mut buf = ValueBuffer::empty(Type::ASCII);
    ifd.find_tag_buf(Tag::ImageDescription, &mut buf).ok()??;
    let json = buf.as_bytes().strip_prefix(CLIP_KEYWORD.as_bytes())?.strip_prefix(b"\n")?;
    let json = json.strip_suffix(b"\0").unwrap_or(json);
    if json.len() > MAX_PNG_CLIP {
        return None;
    }
    craft_geom::path::with_anchor_budget(craft_geom::path::MAX_READ_ANCHORS, || serde_json::from_slice(json).ok())
}

const PSD_COMP_LEFT_OUT_SPOTS: &str = "PSD spot channels were left out: the selected layer comp was imported as editable layers";
pub const PSD_CLIP_LEFT_OUT: &str = "the PSD clipping path was left out because it is too large to store";

/// [`raster_image`] of a PSD or PSB file.
pub fn psd_image(file: &PsdSource<'_>) -> Result<RasterImage> {
    psd_image_within(file, u64::MAX)
}

/// [`psd_image`] within `most` bytes when the file's [`PsdSource::raster_allowance`] is more.
fn psd_image_within(file: &PsdSource<'_>, most: u64) -> Result<RasterImage> {
    let allowance = file.raster_allowance().min(most);
    let spot = psd_spot_image_within(file, &cms::active(), allowance);
    vectorcraft_doc::cancel::check()?;
    match spot {
        Ok(Some(img)) => Ok(img),
        Ok(None) => psd_composite_within(file, allowance),
        Err(SpotError::Unavailable(error) | SpotError::Damaged(error)) if !file.is_readable() => Err(err(error)),
        Err(error) => psd_composite_within(file, allowance).map(|mut img| {
            img.note = joined_notes([Some(error.note()), img.note.take()]);
            img
        }),
    }
}

/// The notes of `notes` as one.
fn joined_notes(notes: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    notes.into_iter().flatten().reduce(|all, note| format!("{all}. {note}"))
}

/// Report the printing channels that a layer comp's editable layers leave out.
pub fn psd_comp_spot_note<'a>(file: impl Into<PsdSource<'a>>) -> Option<String> {
    match psdread::has_spots(&file.into()) {
        Ok(true) => Some(PSD_COMP_LEFT_OUT_SPOTS.into()),
        Ok(false) => None,
        Err(e) => Some(SpotError::Unavailable(e).note()),
    }
}

/// A PSD's merged image with its named printing channels.
pub fn psd_spot_image<'a>(file: impl Into<PsdSource<'a>>, cms: &cms::Cms) -> std::result::Result<Option<RasterImage>, SpotError> {
    let file = file.into();
    psd_spot_image_within(&file, cms, file.raster_allowance())
}

/// [`psd_spot_image`] within `allowance` bytes.
fn psd_spot_image_within(file: &PsdSource<'_>, cms: &cms::Cms, allowance: u64) -> std::result::Result<Option<RasterImage>, SpotError> {
    let Some(psdread::SpotImage { plates, icc, profile_note }) = psdread::decode_spots(file, allowance, cms)? else {
        return Ok(None);
    };
    let ppi = super::ppi::psd_resolution(file);
    let path = psdread::clipping_path(file);
    let canceled = |e: vectorcraft_doc::cancel::Cancelled| SpotError::Unavailable(e.to_string());
    let blob = ImageBlob::psd_separated_tiff_cancellable(&plates, ppi, path.as_ref(), icc)
        .map_err(canceled)?
        .ok_or_else(|| SpotError::Unavailable("the plates couldn't be stored".into()))?;
    let had_clip = path.is_some();
    let clip = path.filter(|_| blob.separated_clip().is_some());
    let cut_short = psdread::merged_cut_short(file).map_err(canceled)?.then_some(psdread::MERGED_CUT_SHORT);
    let notes = [cut_short, (had_clip && clip.is_none()).then_some(PSD_CLIP_LEFT_OUT), profile_note];
    Ok(Some(RasterImage {
        key: blob.content_key(),
        blob,
        width: plates.width,
        height: plates.height,
        ppi,
        clip: clip.map(|p| (p, craft_geom::FillRule::EvenOdd)),
        note: joined_notes(notes.map(|note| note.map(str::to_string))),
        icc_left_out: false,
        untagged: false,
        embedded_profile: None,
        gray: false,
        spot_swatches: true,
    }))
}

/// A PSD's merged process or RGB image without extra channels.
pub fn psd_composite<'a>(file: impl Into<PsdSource<'a>>) -> Result<RasterImage> {
    psd_composite_within(&file.into(), u64::MAX)
}

/// [`psd_composite`] within `most` bytes when the file's [`PsdSource::raster_allowance`] is more.
/// Its note says when the file ends inside the merged image, and when rows of that image end early.
fn psd_composite_within(file: &PsdSource<'_>, most: u64) -> Result<RasterImage> {
    let merged = psd_merged_within(file, most);
    vectorcraft_doc::cancel::check()?;
    let (mut img, short_rows) = merged?;
    let cut_short = psdread::merged_cut_short(file)?.then(|| psdread::MERGED_CUT_SHORT.to_string());
    let short_rows = short_rows.then(|| psdread::MERGED_ROWS_SHORT.to_string());
    img.note = joined_notes([cut_short, short_rows, img.note.take()]);
    Ok(img)
}

/// [`psd_composite_within`] without the notes about missing pixels, and whether rows end early
/// ([`psdread::Samples::short_rows`]). Opaque CMYK whose inks don't fit is read in RGB within
/// [`MAX_RASTER_ALLOC`] at most.
fn psd_merged_within(file: &PsdSource<'_>, most: u64) -> Result<(RasterImage, bool)> {
    let allowance = file.raster_allowance().min(most);
    let ppi = super::ppi::psd_resolution(file);
    if let Some(psdread::InkImage { image: mut native, note, short_rows }) = psdread::decode_cmyk(file, allowance).map_err(err)? {
        native.meta.dpi = ppi.map(|(x, y)| (x as f32, y as f32));
        let clip = psdread::clipping_path(file).and_then(|path| {
            let json = serde_json::to_string(&path).ok().filter(|j| j.len() <= MAX_PNG_CLIP)?;
            native.meta.text.push(("Description".into(), format!("{CLIP_KEYWORD}\n{json}")));
            Some((path, craft_geom::FillRule::EvenOdd))
        });
        let data =
            craft_image_codecs::encode(&native, craft_image_codecs::Format::Tiff, &craft_image_codecs::EncodeOptions::default()).map_err(err)?;
        let mut img = stored(data, "image/tiff", native.dimensions(), ppi)?;
        img.clip = clip;
        img.note = note;
        return Ok((img, short_rows));
    }
    let allowance = if psdread::opaque_cmyk(file) { allowance.min(MAX_RASTER_ALLOC) } else { allowance };
    let psdread::TaggedImage { img, icc, note, short_rows } = psdread::decode_tagged(file, allowance).map_err(err)?;
    let mut img = samples_png(img, icc, ppi)?;
    img.note = if psdread::is_multichannel(file) { Some(psdread::MULTICHANNEL_NOTE.into()) } else { note };
    Ok((png_with_clip(img, psdread::clipping_path(file)), short_rows))
}

/// The keys that the merged image of a PSD or PSB file has in documents of versions of the app up to 0.27, where
/// they stored it in another form than [`psd_composite`] gives: as a PNG written in one piece, with 8-bit RGBA
/// pixels, inks converted by the active color settings, and no ICC profile. The first key is that of the PNG
/// without the clipping path of the file, which versions up to 0.24 left out. An image that takes more than
/// [`MAX_RASTER_ALLOC`] bytes to decode is an error: those versions refused it.
pub fn older_psd_composite_keys<'a>(file: impl Into<PsdSource<'a>>) -> Result<Vec<String>> {
    let file = file.into();
    let cms = cms::active();
    let allowance = file.raster_allowance().min(MAX_RASTER_ALLOC);
    let (pixels, _) = psdread::decode_rgba(&file, allowance, |inks| cms.cmyk_to_srgb(inks, false)).map_err(err)?;
    let img = png_at_once(&image::DynamicImage::ImageRgba8(pixels), None, super::ppi::psd_resolution(&file))?;
    let mut keys = vec![img.key.clone()];
    if let Some(path) = psdread::clipping_path(&file) {
        keys.push(png_with_clip(img, Some(path)).key);
    }
    Ok(keys)
}

/// A fallback after damaged spots must be intact when it would replace the file's layers.
pub fn psd_composite_before_layers<'a>(file: impl Into<PsdSource<'a>>) -> Result<RasterImage> {
    let file = file.into();
    psdread::check_merged_packbits(&file, file.raster_allowance()).map_err(err)?;
    psd_composite(&file)
}

/// Record the file clipping path, the plate timestamps and the spot plates when creating a preview.
pub fn preview_with_clip(blob: ImageBlob) -> ImageBlob {
    preview_with_metadata(blob, false)
}

/// Keep a preview's file clipping path, for multi-file DCS the TIFF's plate timestamps, and that the
/// image has the spot plates of a PSD or PSB file ([`preview_had_spot_plates`]).
/// A save without linked files retains only the preview. A retained preview still belongs to
/// its original resource key, even if the reopened TIFF's plate timestamps have changed.
pub fn preview_with_metadata(mut blob: ImageBlob, kept_preview: bool) -> ImageBlob {
    let Some(proxy) = blob.proxy.as_ref().filter(|p| !std::sync::Arc::ptr_eq(p, &blob.bytes)) else { return blob };
    let mut entries = vec![];
    if let Some((keyword, clip)) = image_clip(&blob).map(|c| (CLIP_KEYWORD, c)).or_else(|| blob.separated_clip().map(|c| (DCS_CLIP_KEYWORD, c)))
        && png_text_clip(proxy, keyword).is_none()
        && let Some(json) = serde_json::to_string(&clip).ok().filter(|j| j.len() <= MAX_PNG_CLIP)
    {
        entries.push((keyword, json.into()));
    }
    if !kept_preview && png_text(proxy, DCS_STAMPS_KEYWORD).is_none() && preview_dcs_key(proxy).is_none_or(|key| key == blob.content_key()) {
        entries.extend(dcs_stamp_text(&blob));
    }
    if blob.is_psd_separated() && !preview_had_spot_plates(proxy) {
        entries.push((SPOT_PLATES_KEYWORD, "yes".into()));
    }
    if !entries.is_empty() {
        blob.proxy = Some(std::sync::Arc::new(vectorcraft_render::encode::png::with_text(proxy.to_vec(), &entries)));
    }
    blob
}

/// An image as a document of its physical size at the resolution it declares (as Place sizes it;
/// 72 ppi, 1 px = 1 pt, when it declares none), the image named after the file.
pub fn raster_doc(name: &str, bytes: &[u8]) -> Result<Document> {
    image_doc(name, raster_image(bytes)?)
}

/// [`raster_doc`], with what the image leaves out of its file ([`RasterImage::note`]).
pub fn noted_raster_doc(name: &str, bytes: &[u8]) -> Result<(Document, Option<String>)> {
    let mut img = raster_image(bytes)?;
    let note = img.note.take();
    Ok((image_doc(name, img)?, note))
}

/// [`raster_doc`] of an image already read.
pub fn image_doc(name: &str, img: RasterImage) -> Result<Document> {
    let spots = img.swatch_plates();
    let RasterImage { key, blob, width, height, ppi, clip, .. } = img;
    let (sx, sy) = pt_per_px(ppi);
    let mut d = Document::new(width as f64 * sx, height as f64 * sy);
    for (name, [c, m, y, k]) in spots {
        let swatch = Swatch { name: name.clone(), paint: Paint::solid(Color::cmyk(c, m, y, k)), global: true, spot: true };
        if let Some(existing) = d.swatch_mut(&name) {
            *existing = swatch;
        } else {
            d.swatches.push(swatch);
        }
    }
    let layer = d.layers[0].id;
    let id = d.alloc_id();
    let xf = Affine::scale_non_uniform(sx, sy);
    let n = Node::new(
        id,
        NodeKind::Image(Box::new(ImageObject { key: key.clone(), width, height, xf, link: None, placement: Default::default(), pixels: None })),
    );
    let mut n = file_clipped(&mut d, n, clip.map(|(path, _)| path));
    n.name = Some(name.to_string());
    d.images.insert(key, blob);
    d.insert(Some(layer), 0, n).map_err(err)?;
    Ok(d)
}

/// Image `image` of `d` clipped by `clip`, the clipping path its file names in the image's pixel
/// space (a PSD or PSB file's, [`psdread::clipping_path`]): a clip group of that path (even-odd,
/// with no paint) and the image. Without one the image stays as it is.
pub fn file_clipped(d: &mut Document, image: Node, clip: Option<craft_geom::PathData>) -> Node {
    let (Some(mut path), NodeKind::Image(im)) = (clip, &image.kind) else { return image };
    path.transform(im.xf);
    let none = vectorcraft_color::Paint::None;
    let mut clip = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::basic(none.clone(), none, 0.0));
    if let NodeKind::Path { clipping, rule, .. } = &mut clip.kind {
        *clipping = true;
        *rule = craft_geom::FillRule::EvenOdd;
    }
    Node::new(d.alloc_id(), NodeKind::Group { children: vec![std::sync::Arc::new(clip), std::sync::Arc::new(image)], clip: true })
}

/// Whether `bytes` are a PNG, JPEG, GIF or WebP file, the formats [`raster_image`] keeps
/// as they are after reading only their header, or a `.pcraft` document, whose full-size composite
/// or preview it keeps the same way.
pub fn kept_unread(bytes: &[u8]) -> bool {
    craft_image_codecs::detect(bytes).is_some_and(keeps_encoded_kind) || is_pcraft(bytes)
}

/// Whether an image of `kind` keeps the bytes of its file when it isn't turned.
fn keeps_encoded_kind(kind: ImageFormat) -> bool {
    use ImageFormat as F;
    matches!(kind, F::Png | F::Jpeg | F::Gif | F::WebP)
}

/// The EXIF orientation that turns or flips the image `bytes` of `kind`.
fn raster_orientation(bytes: &[u8], kind: ImageFormat) -> Option<image::metadata::Orientation> {
    (keeps_encoded_kind(kind) || kind == ImageFormat::Tiff).then(|| vectorcraft_doc::cmyk::exif_orientation(bytes)).flatten()
}

/// Whether the raster reader keeps the encoded image without decoding its pixels.
pub(super) fn keeps_without_pixels(bytes: &[u8]) -> bool {
    craft_image_codecs::detect(bytes).is_some_and(|kind| keeps_encoded_kind(kind) && raster_orientation(bytes, kind).is_none())
}

/// `blob`, an image [`raster_image`] read from a file, ready to keep. When `unread` (the
/// file is one [`kept_unread`] names), its pixels are decoded once to check that they can be read,
/// and a `linked` image's preview is made from that decode ([`ImageBlob::checked_with_proxy`]);
/// otherwise a `linked` image gets its preview ([`ImageBlob::with_proxy`]). The preview keeps the
/// clipping path the image keeps ([`preview_with_clip`]). An error when the pixels can't
/// be read.
pub fn readable(blob: ImageBlob, unread: bool, linked: bool) -> Result<ImageBlob> {
    if !unread {
        return Ok(if linked { preview_with_clip(blob.with_proxy()) } else { blob });
    }
    blob.checked_with_proxy(linked).map(preview_with_clip).ok_or_else(|| EngineError::Other("the image's pixels can't be read".into()))
}

/// [`readable`], and the pixels it decoded are kept in the image store the renderers share
/// ([`vectorcraft_render::keep_decoded_image`]), so the first frame that draws the image finds
/// them there and does not decode the file again.
pub fn readable_and_kept(blob: ImageBlob, unread: bool, linked: bool) -> Result<ImageBlob> {
    if !unread {
        return readable(blob, unread, linked);
    }
    let (blob, pixels) = blob.checked_with_pixels(linked).ok_or_else(|| EngineError::Other("the image's pixels can't be read".into()))?;
    let blob = preview_with_clip(blob);
    if let Some(pixels) = pixels {
        vectorcraft_render::keep_decoded_image(&blob, pixels);
    }
    Ok(blob)
}
