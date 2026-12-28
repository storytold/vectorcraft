//! Images whose pixels take more memory than one image may, stored as PNG a band of rows at a time from
//! the top: BMP, Targa, PCX and Pixar pictures, and TIFFs whose orientation turns them. The limit holds
//! for each band.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;

use craft_image_codecs::{CodecError, Image};
use vectorcraft_doc::cancel;
use vectorcraft_doc::cmyk::zeroed;
use vectorcraft_doc::png_rows::{PngParts, Rows, band_writer_buffer_bytes, png_from_bands};
use vectorcraft_doc::source::{SourceError, need_disk, need_memory};

use super::load::{RasterImage, err, stored};
use super::{EngineError, Result};

/// About how many bytes of RGBA pixels are read at a time.
const BAND_BYTES: u64 = 16 << 20;

/// The most bytes that a band takes for each byte of its RGBA pixels: the bytes of the file, the decoded
/// samples, their RGBA copy and the rows the PNG writer has yet to compress.
const COPIES: u64 = 5;

/// Why reading stopped.
pub(super) enum Stop {
    /// The codec could not decode the pixels or write the PNG.
    Codec(CodecError),
    /// Reading a band, checking the available space or checking for cancellation failed.
    Read(EngineError),
}

impl From<CodecError> for Stop {
    fn from(e: CodecError) -> Self {
        Self::Codec(e)
    }
}

impl From<SourceError> for Stop {
    fn from(e: SourceError) -> Self {
        Self::Read(e.into())
    }
}

impl From<cancel::Cancelled> for Stop {
    fn from(e: cancel::Cancelled) -> Self {
        Self::Read(e.into())
    }
}

impl From<Stop> for EngineError {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Codec(e) => err(e),
            Stop::Read(e) => e,
        }
    }
}

/// The rows in each band of an image `width` pixels wide. The count targets [`BAND_BYTES`] as RGBA
/// within `allowance` and is clamped to 1 through 65,535. The caller checks that one row fits.
pub(super) fn band_rows(width: u32, allowance: u64) -> u32 {
    let row = u64::from(width.max(1)) * 4;
    (BAND_BYTES.min(allowance) / row).clamp(1, u64::from(u16::MAX)) as u32
}

/// The memory that reading bands of `band` rows of 8-bit pixels takes beside the PNG, `width` pixels
/// a row.
pub(super) fn band_room(width: u32, band: u32) -> u64 {
    (u64::from(width) * u64::from(band) * 4).saturating_mul(COPIES).saturating_add(band_writer_buffer_bytes())
}

/// The bands of `band` rows of an image `height` rows high, from the top. The last one may be shorter.
pub(super) fn bands(height: u32, band: u32) -> impl Iterator<Item = Range<u32>> {
    let band = band.max(1);
    (0..height.div_ceil(band)).map(move |i| {
        let start = i * band;
        start..start.saturating_add(band).min(height)
    })
}

/// The image of `rows`, whose samples `read` gives for each of its [`bands`] of `band` rows. The free
/// memory has to hold `room` bytes before the PNG writer starts and before each band, and the PNG at
/// the end.
pub(super) fn image(
    rows: Rows,
    icc: Option<Vec<u8>>,
    ppi: Option<(f64, f64)>,
    (band, room): (u32, u64),
    mut read: impl FnMut(Range<u32>) -> Result<Vec<u8>>,
) -> Result<RasterImage> {
    need_memory(room)?;
    let png = png_from_bands::<Stop>(rows, icc, |push| {
        for ys in bands(rows.height, band) {
            cancel::check()?;
            // The PNG has grown since the last band.
            need_memory(room)?;
            let height = ys.end - ys.start;
            let samples = read(ys).map_err(Stop::Read)?;
            push(&Image::from_raw(rows.width, height, rows.layout, rows.sample, samples)?)?;
        }
        Ok(())
    })?;
    finished(png, (rows.width, rows.height), ppi)
}

/// The image that `png` holds, of `size` and resolution `ppi`.
pub(super) fn finished(png: PngParts, size: (u32, u32), ppi: Option<(f64, f64)>) -> Result<RasterImage> {
    need_memory(png.bytes())?;
    stored(png.into_file(ppi).map_err(err)?, "image/png", size, ppi)
}

/// The image data of one band of a BMP or Targa file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Part {
    /// What a decoder has to read in front of the file's data to start at the band's first pixel.
    pub before: Vec<u8>,
    /// Where the band's data is in the file.
    pub data: Range<u64>,
}

/// A part of an image in a [`Spool`].
struct Block {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    /// Where its samples start in the file.
    at: u64,
}

/// The parts of an image in the order they are decoded, kept in a temporary file until its rows can be
/// put together from the top. The system deletes the file when it is closed.
pub(super) struct Spool {
    file: File,
    blocks: Vec<Block>,
    len: u64,
    /// The bytes of a pixel.
    pixel: usize,
}

impl Spool {
    /// One for an image of `len` bytes in all, `pixel` bytes to a pixel. The disk has to have room for it.
    pub(super) fn new(len: u64, pixel: usize) -> Result<Self> {
        need_disk(&std::env::temp_dir(), len)?;
        Ok(Self { file: temporary_file().map_err(SourceError::from)?, blocks: vec![], len: 0, pixel })
    }

    /// Keeps `part`, whose top left pixel is at (`x`, `y`) in the image.
    pub(super) fn push(&mut self, (x, y): (u32, u32), part: &Image) -> std::result::Result<(), SourceError> {
        let (width, height) = part.dimensions();
        self.file.write_all(part.data())?;
        self.blocks.push(Block { x, y, width, height, at: self.len });
        self.len += part.data().len() as u64;
        Ok(())
    }

    /// The samples of the rows `ys` of the image, which is `width` pixels wide.
    pub(super) fn rows(&mut self, width: u32, ys: Range<u32>) -> Result<Vec<u8>> {
        let stride = width as usize * self.pixel;
        let mut out = zeroed(stride * (ys.end - ys.start) as usize).map_err(err)?;
        for block in &self.blocks {
            let (top, bottom) = (ys.start.max(block.y), ys.end.min(block.y + block.height));
            if top >= bottom {
                continue;
            }
            cancel::check()?;
            let row = block.width as usize * self.pixel;
            let skipped = u64::from(top - block.y) * row as u64;
            self.file.seek(SeekFrom::Start(block.at + skipped)).map_err(SourceError::from)?;
            let mut part: Vec<u8> = zeroed(row * (bottom - top) as usize).map_err(err)?;
            self.file.read_exact(&mut part).map_err(SourceError::from)?;
            let left = block.x as usize * self.pixel;
            let lines = out.chunks_exact_mut(stride).skip((top - ys.start) as usize);
            for (line, from) in lines.zip(part.chunks_exact(row)) {
                line.get_mut(left..left + row).ok_or_else(|| err("the image's parts don't fit it"))?.copy_from_slice(from);
            }
        }
        Ok(out)
    }
}

#[cfg(not(target_family = "wasm"))]
fn temporary_file() -> std::io::Result<File> {
    tempfile::tempfile()
}

/// The web app has no files on disk and reads every image whole.
#[cfg(target_family = "wasm")]
fn temporary_file() -> std::io::Result<File> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// The samples of `height` rows of `width` RGBA pixels, each of them `pixel`.
pub(super) fn filled(width: u32, height: u32, pixel: [u8; 4]) -> Result<Vec<u8>> {
    let mut out: Vec<u8> = zeroed(width as usize * height as usize * 4).map_err(err)?;
    out.as_chunks_mut::<4>().0.fill(pixel);
    Ok(out)
}
