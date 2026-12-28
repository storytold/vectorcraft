//! TIFF images whose pixels take more memory than one image may. The strips or rows of tiles are
//! decoded a group at a time and written to the PNG that the document stores, so that the limit holds
//! for each group.

use craft_image_codecs::{ChannelLayout, CodecError, DecodeWarning, Limits, SampleType, TiffBands};
use vectorcraft_doc::cancel;
use vectorcraft_doc::png_rows::{Rows, band_writer_buffer_bytes, png_from_bands};
use vectorcraft_doc::source::{SourceError, free_memory, need_memory};

use super::Result;
use super::load::{RasterImage, err, stored, tiff_channels_note, tiff_profile};

/// Extra copies of a group for layout conversion, pending rows, and compression.
const COPIES: u64 = 3;

/// The [`RasterImage::note`] of an image whose last strips or tiles aren't in the file.
pub(super) const CUT_SHORT: &str = "part of this TIFF image is missing: its file is cut short";

/// The [`RasterImage::note`] of an image with unread layer transparency.
pub(super) const LAYERS_LEFT_OUT: &str = "this TIFF image is too large to read transparency from its layers";

/// Why reading stopped.
enum Stop {
    Codec(CodecError),
    Source(SourceError),
}

impl From<CodecError> for Stop {
    fn from(e: CodecError) -> Self {
        Self::Codec(e)
    }
}

impl From<SourceError> for Stop {
    fn from(e: SourceError) -> Self {
        Self::Source(e)
    }
}

/// The image of the upright TIFF or BigTIFF `bytes`, of resolution `ppi`, whose strips or rows of tiles
/// take up to `allowance` bytes each. The free memory has to hold a group of rows and the PNG.
///
/// `None` for an image that isn't read this way: one that isn't 8- or 16-bit gray or RGB once decoded,
/// or that has a strip or a row of tiles past `allowance`; and any image when the free memory isn't
/// known. Transparency that only the Photoshop layers of the file have isn't read, and the image has a
/// note of it ([`LAYERS_LEFT_OUT`]).
pub(super) fn image(bytes: &[u8], ppi: Option<(f64, f64)>, allowance: u64) -> Result<Option<RasterImage>> {
    if free_memory().is_none() {
        return Ok(None);
    }
    let Some(metadata_bytes) = vectorcraft_doc::cmyk::tiff_band_metadata_bytes(bytes) else { return Ok(None) };
    if metadata_bytes != 0 {
        need_memory(metadata_bytes)?;
    }
    let limits = Limits { max_width: u32::MAX, max_height: u32::MAX, max_pixels: u64::MAX, max_alloc: allowance };
    let Ok(mut bands) = TiffBands::open(bytes, None, &limits) else { return Ok(None) };
    let (layout, sample) = (bands.layout(), bands.sample_type());
    let color = matches!(layout, ChannelLayout::Rgb | ChannelLayout::Rgba);
    if !(color || matches!(layout, ChannelLayout::Gray | ChannelLayout::GrayA)) || !matches!(sample, SampleType::U8 | SampleType::U16) {
        return Ok(None);
    }
    // The layers an image read whole gets its transparency from, when they have it. Their copy is let go of.
    let layers = bands.meta.photoshop_layers.take().is_some() && layout == ChannelLayout::Rgb && sample == SampleType::U8;
    let group = bands.group_bytes().map_err(err)? as u64;
    let room = group.saturating_mul(1 + COPIES).saturating_add(bands.decode_scratch_bytes()).saturating_add(band_writer_buffer_bytes());
    need_memory(room)?;
    let (width, height) = bands.dimensions();
    let icc = tiff_profile(bytes, bands.icc.take()).filter(|icc| !icc.is_empty());
    let space = if color { *b"RGB " } else { *b"GRAY" };
    let fits = |icc: &Vec<u8>| vectorcraft_doc::cmyk::icc_color_space(icc) == Some(space);
    let icc_left_out = color && icc.as_ref().is_some_and(|icc| !fits(icc));
    let png = png_from_bands::<Stop>(Rows { width, height, layout, sample }, icc.filter(fits), |push| {
        cancel::check().map_err(SourceError::from)?;
        vectorcraft_doc::decode::note_decode();
        bands.decode(|_, _, rows| {
            cancel::check().map_err(SourceError::from)?;
            // The PNG has grown since the last group.
            need_memory(room)?;
            push(rows)
        })
    });
    let png = png.map_err(|e| match e {
        Stop::Codec(e) => err(e),
        Stop::Source(e) => e.into(),
    })?;
    need_memory(png.bytes())?;
    let img = stored(png.into_file(ppi).map_err(err)?, "image/png", (width, height), ppi)?;
    let cut = bands.warnings.iter().any(|w| matches!(w, DecodeWarning::Truncated { .. }));
    let channels = if cut || layers { tiff_channels_note(bytes) } else { None };
    let notes: Vec<_> = [cut.then_some(CUT_SHORT), layers.then_some(LAYERS_LEFT_OUT), channels.as_deref()].into_iter().flatten().collect();
    let note = (!notes.is_empty()).then(|| notes.join(". "));
    Ok(Some(RasterImage { icc_left_out, note, ..img }))
}
