//! TIFF images whose pixels take more memory than one image may. The strips or rows of tiles are
//! decoded a group at a time and written to the PNG that the document stores, so that the limit holds
//! for each group. The groups of an image whose orientation puts its rows in another order are kept in a
//! temporary file first.

use craft_image_codecs::{ChannelLayout, DecodeWarning, Limits, SampleType, TiffBands};
use image::metadata::Orientation;
use vectorcraft_doc::cancel;
use vectorcraft_doc::png_rows::{Rows, band_writer_buffer_bytes, png_from_bands};
use vectorcraft_doc::source::{free_memory, need_memory};

use super::Result;
use super::by_rows::{self, Spool, Stop, finished};
use super::load::{RasterImage, err, tiff_channels_note, tiff_profile};

/// Extra copies of a group for layout conversion, pending rows, and compression.
const COPIES: u64 = 3;

/// The [`RasterImage::note`] of an image whose last strips or tiles aren't in the file.
pub(super) const CUT_SHORT: &str = "part of this TIFF image is missing: its file is cut short";

/// The [`RasterImage::note`] of an image with unread layer transparency.
pub(super) const LAYERS_LEFT_OUT: &str = "this TIFF image is too large to read transparency from its layers";

/// The [`RasterImage::note`] of the image of TIFF `bytes`: that its file is `cut` short, that the
/// transparency of its `layers` isn't read, and the extra channels left out. `None` without the first two:
/// the caller adds the last one to an image without a note.
pub(super) fn note(bytes: &[u8], cut: bool, layers: bool) -> Option<String> {
    let channels = if cut || layers { tiff_channels_note(bytes) } else { None };
    let notes: Vec<_> = [cut.then_some(CUT_SHORT), layers.then_some(LAYERS_LEFT_OUT), channels.as_deref()].into_iter().flatten().collect();
    (!notes.is_empty()).then(|| notes.join(". "))
}

/// The image of the TIFF or BigTIFF `bytes`, turned as `orientation` says, whose strips or rows of tiles
/// take up to `allowance` bytes each. `ppi` is the resolution of the turned image. The free memory has to
/// hold a group of rows and the PNG, and the disk the samples of an image whose rows change their order.
///
/// `None` for an image that isn't read this way: one that isn't 8- or 16-bit gray or RGB once decoded,
/// or that has a strip, a row of tiles or a turned row past `allowance`; and any image when the free
/// memory isn't known. Transparency that only the Photoshop layers of the file have isn't read, and the
/// image has a note of it ([`LAYERS_LEFT_OUT`]).
pub(super) fn image(bytes: &[u8], orientation: Option<Orientation>, ppi: Option<(f64, f64)>, allowance: u64) -> Result<Option<RasterImage>> {
    if free_memory().is_none() {
        return Ok(None);
    }
    let Some(metadata_bytes) = vectorcraft_doc::cmyk::tiff_band_metadata_bytes(bytes) else { return Ok(None) };
    if metadata_bytes != 0 {
        need_memory(metadata_bytes)?;
    }
    let limits = Limits { max_width: u32::MAX, max_height: u32::MAX, max_pixels: u64::MAX, max_alloc: allowance };
    let Ok(bands) = TiffBands::open(bytes, None, &limits) else { return Ok(None) };
    let turn = orientation.map_or(1, |o| u16::from(o.to_exif()));
    let mut bands = match turn {
        1 => bands,
        turn if turn == bands.orientation() => bands.upright(),
        _ => return Ok(None),
    };
    let (layout, sample) = (bands.layout(), bands.sample_type());
    let color = matches!(layout, ChannelLayout::Rgb | ChannelLayout::Rgba);
    if !(color || matches!(layout, ChannelLayout::Gray | ChannelLayout::GrayA)) || !matches!(sample, SampleType::U8 | SampleType::U16) {
        return Ok(None);
    }
    let (width, height) = bands.dimensions();
    let pixel = layout.channels() * sample.bytes();
    let stride = u64::from(width) * pixel as u64;
    if stride > allowance {
        return Ok(None);
    }
    // The layers an image read whole gets its transparency from, when they have it. Their copy is let go of.
    let layers = bands.meta.photoshop_layers.take().is_some() && layout == ChannelLayout::Rgb && sample == SampleType::U8;
    let group = bands.group_bytes().map_err(err)? as u64;
    // A turned group is a second buffer.
    let copies = COPIES + u64::from(turn != 1);
    let held = |rows: u64| rows.saturating_mul(1 + copies).saturating_add(band_writer_buffer_bytes());
    let room = held(group).saturating_add(bands.decode_scratch_bytes());
    need_memory(room)?;
    let icc = tiff_profile(bytes, bands.icc.take()).filter(|icc| !icc.is_empty());
    let space = if color { *b"RGB " } else { *b"GRAY" };
    let fits = |icc: &Vec<u8>| vectorcraft_doc::cmyk::icc_color_space(icc) == Some(space);
    let icc_left_out = color && icc.as_ref().is_some_and(|icc| !fits(icc));
    let (rows, icc) = (Rows { width, height, layout, sample }, icc.filter(fits));
    let img = if turn <= 2 {
        // The groups come from the top, each as wide as the image.
        let png = png_from_bands::<Stop>(rows, icc, |push| {
            cancel::check()?;
            vectorcraft_doc::decode::note_decode();
            bands.decode(|_, _, rows| {
                cancel::check()?;
                // The PNG has grown since the last group.
                need_memory(room)?;
                push(rows)
            })
        })?;
        finished(png, (width, height), ppi)?
    } else {
        cancel::check()?;
        let mut spool = Spool::new(stride.saturating_mul(u64::from(height)), pixel)?;
        vectorcraft_doc::decode::note_decode();
        bands.decode::<Stop>(|x, y, part| {
            cancel::check()?;
            need_memory(room)?;
            Ok(spool.push((x, y), part)?)
        })?;
        let band = u32::try_from(group / stride.max(1)).unwrap_or(u32::MAX).max(1);
        let room = held(stride.saturating_mul(u64::from(band)));
        by_rows::image(rows, icc, ppi, (band, room), |ys| spool.rows(width, ys))?
    };
    let cut = bands.warnings.iter().any(|w| matches!(w, DecodeWarning::Truncated { .. }));
    Ok(Some(RasterImage { icc_left_out, note: note(bytes, cut, layers), ..img }))
}
