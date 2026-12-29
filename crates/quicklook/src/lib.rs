//! Bounded, read-only extraction of the preview a native file embeds: thumbnails scaled from the
//! save's PNG without loading the document.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;
use vectorcraft_format::{FormatError, ReadCaps};

/// Largest file this crate reads (bytes on disk).
pub const MAX_FILE: u64 = 512 << 20;
/// Largest side of a thumbnail in pixels, whatever the caller asks for.
pub const MAX_THUMBNAIL_SIDE: u32 = 2048;
/// Largest side of an embedded preview this crate decodes (VectorCraft writes at most
/// [`vectorcraft_format::PREVIEW_SIDE`]; other writers may differ).
pub const MAX_EMBEDDED_SIDE: u32 = 4096;
/// Allocation limit for PNG decoding and for converting decoded pixels to RGBA8.
const MAX_DECODE_ALLOC: u64 = 64 << 20;
/// Limits on the JSON and on the data after it when the preview is stored there: 256 MiB each.
pub const PREVIEW_CAPS: ReadCaps = ReadCaps { json: 256 << 20, blobs: 256 << 20 };
// Finder may make many requests per folder. Independently bound disk reads, decoded JSON,
// decoded tail work through the preview entry, and the PNG's pixel dimensions.
const FINDER_INPUT_LIMIT: u64 = 32 << 20;
const FINDER_CAPS: ReadCaps = ReadCaps { json: 16 << 20, blobs: 16 << 20 };
const FINDER_IMAGE_SIDE: u32 = 2048;

/// Why a file's embedded preview can't be shown.
#[derive(Debug, thiserror::Error)]
pub enum QuickLookError {
    #[error("can't read the file: {0}")]
    Read(String),
    #[error("the file is {} MB; the preview reader reads at most {} MB", .0 >> 20, MAX_FILE >> 20)]
    TooLarge(u64),
    #[error("the file exceeds the preview reader's limits ({} MiB of JSON or {} MiB of data after it when the preview is stored there)", PREVIEW_CAPS.json >> 20, PREVIEW_CAPS.blobs >> 20)]
    ReadLimit,
    #[error("the file exceeds Finder's preview read budget")]
    FinderReadLimit,
    #[error(transparent)]
    Format(#[from] FormatError),
    #[error("the file has no preview")]
    NoPreview,
    #[error("the embedded preview can't be read: {0}")]
    BadPreview(String),
    #[error("the document shows nothing")]
    Empty,
}
pub type Result<T> = std::result::Result<T, QuickLookError>;

/// The file at `path`, refused past `max` bytes (checked on the open file and while reading, so a
/// file that grows meanwhile is still capped).
pub fn read_file(path: &Path, max: u64) -> Result<Vec<u8>> {
    let read_err = |e: std::io::Error| QuickLookError::Read(e.to_string());
    let f = open_regular(path)?;
    let len = f.metadata().map_err(read_err)?.len();
    if len > max {
        return Err(QuickLookError::TooLarge(len));
    }
    let capacity = usize::try_from(len).map_err(|_| QuickLookError::TooLarge(len))?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(capacity).map_err(|e| QuickLookError::Read(e.to_string()))?;
    f.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(read_err)?;
    let read = bytes.len() as u64;
    if read > max {
        return Err(QuickLookError::TooLarge(read));
    }
    Ok(bytes)
}

/// Open a regular file for reading. On Unix, a nonblocking open lets the file type check reject FIFOs.
pub fn open_regular(path: &Path) -> Result<File> {
    let read_err = |e: std::io::Error| QuickLookError::Read(e.to_string());
    // Opening a FIFO can block before the descriptor can be checked. Nonblocking open still
    // permits regular files and lets the check below reject special files via the descriptor.
    #[cfg(unix)]
    let f = {
        use rustix::fs::{Mode, OFlags, open};
        File::from(open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()).map_err(|e| read_err(e.into()))?)
    };
    #[cfg(not(unix))]
    let f = File::open(path).map_err(read_err)?;
    let metadata = f.metadata().map_err(read_err)?;
    if !metadata.is_file() {
        return Err(QuickLookError::Read("not a regular file".into()));
    }
    Ok(f)
}

/// Straight-alpha RGBA8 pixels, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// `width` × `height` fitted into `max_w` × `max_h` (each capped at [`MAX_THUMBNAIL_SIDE`]),
/// keeping its proportions, at least 1 pixel a side; `None` for an empty size or a bound that
/// isn't finite or is smaller than one pixel.
pub fn fit(width: u32, height: u32, max_w: f64, max_h: f64) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || !(max_w.is_finite() && max_h.is_finite() && max_w >= 1.0 && max_h >= 1.0) {
        return None;
    }
    let cap = f64::from(MAX_THUMBNAIL_SIDE);
    let (mw, mh) = (max_w.min(cap), max_h.min(cap));
    let k = (mw / f64::from(width)).min(mh / f64::from(height));
    let side = |v: u32, m: f64| (f64::from(v) * k).round().clamp(1.0, m) as u32;
    Some((side(width, mw), side(height, mh)))
}

impl Picture {
    /// Encoded as an 8-bit RGBA PNG without metadata.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        use image::ImageEncoder as _;
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(&self.rgba, self.width, self.height, image::ExtendedColorType::Rgba8)
            .map_err(|e| QuickLookError::BadPreview(e.to_string()))?;
        Ok(out)
    }
}

/// The thumbnail of a native file: its embedded preview scaled to fit `max_w` × `max_h` pixels.
/// The document isn't read.
pub fn thumbnail(bytes: &[u8], max_w: f64, max_h: f64) -> Result<Picture> {
    scaled(embedded_preview(bytes)?, max_w, max_h)
}

/// [`thumbnail`] `side` pixels on its longer side, scaled down from an embedded preview at least
/// that large; `Ok(None)` when the preview is smaller.
pub fn thumbnail_down_to(bytes: &[u8], side: u32) -> Result<Option<Picture>> {
    let img = embedded_preview(bytes)?;
    if img.width().max(img.height()) < side {
        return Ok(None);
    }
    scaled(img, f64::from(side), f64::from(side)).map(Some)
}

fn scaled(img: image::DynamicImage, max_w: f64, max_h: f64) -> Result<Picture> {
    let (w, h) = fit(img.width(), img.height(), max_w, max_h).ok_or(QuickLookError::Empty)?;
    let mut img = rgba_within_budget(img, MAX_DECODE_ALLOC)?;
    if (w, h) != img.dimensions() {
        // The filter samples each channel independently. Scale premultiplied pixels so colors
        // in transparent areas cannot bleed into the visible edges.
        for pixel in img.pixels_mut() {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel.0[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
        img = image::imageops::resize(&img, w, h, image::imageops::FilterType::CatmullRom);
        for pixel in img.pixels_mut() {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel.0[..3] {
                let rounded = u16::from(*channel) * 255 + alpha / 2;
                *channel = rounded.checked_div(alpha).unwrap_or(0).min(255) as u8;
            }
        }
    }
    Ok(Picture { width: w, height: h, rgba: img.into_raw() })
}

fn rgba_within_budget(img: image::DynamicImage, max_alloc: u64) -> Result<image::RgbaImage> {
    // Conversion allocates the RGBA8 destination while the decoded pixels are still live.
    let conversion_bytes = if matches!(&img, image::DynamicImage::ImageRgba8(_)) { 0 } else { u64::from(img.width()) * u64::from(img.height()) * 4 };
    if img.as_bytes().len() as u64 + conversion_bytes > max_alloc {
        return Err(QuickLookError::BadPreview("RGBA conversion exceeds the preview memory limit".into()));
    }
    Ok(img.into_rgba8())
}

/// An embedded preview, decoded within [`MAX_EMBEDDED_SIDE`] and a memory cap.
fn decode_png(png: &[u8], side_limit: u32) -> Result<image::DynamicImage> {
    let bad = |e: image::ImageError| QuickLookError::BadPreview(e.to_string());
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(side_limit);
    limits.max_image_height = Some(side_limit);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    let img = reader.decode().map_err(bad)?;
    if img.width() == 0 || img.height() == 0 {
        return Err(QuickLookError::Empty);
    }
    Ok(img)
}

fn embedded_preview(bytes: &[u8]) -> Result<image::DynamicImage> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(QuickLookError::TooLarge(bytes.len() as u64));
    }
    let png = vectorcraft_format::preview_checked_within(bytes, PREVIEW_CAPS)
        .map_err(|e| match e {
            FormatError::TooBig => QuickLookError::ReadLimit,
            e => e.into(),
        })?
        .ok_or(QuickLookError::NoPreview)?;
    decode_png(&png, MAX_EMBEDDED_SIDE)
}

/// Read an embedded thumbnail from a file that [`open_regular`] opened, reading its JSON and any preview blob
/// without loading the remaining blob data. The picture is scaled up or down to fit `max_w` by `max_h` pixels.
/// Bounds below one pixel or non-finite bounds give [`QuickLookError::Empty`]. `max_file` may lower the crate's
/// on-disk limit. The read ends with a read error when `stop` returns true, which is asked before each read.
pub fn thumbnail_from_opened(file: File, max_file: u64, max_w: f64, max_h: f64, stop: impl Fn() -> bool) -> Result<Picture> {
    let max_file = max_file.min(MAX_FILE);
    let len = file.metadata().map_err(|err| QuickLookError::Read(err.to_string()))?.len();
    if len > max_file {
        return Err(QuickLookError::TooLarge(len));
    }
    thumbnail_from_reader(file, max_file, max_w, max_h, stop)
}

/// Check for cancellation before each read and record I/O failures for the caller.
struct PreviewReader<R, S> {
    inner: R,
    stop: S,
    error: Option<String>,
}

impl<R: Read, S: Fn() -> bool> Read for PreviewReader<R, S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let result = if (self.stop)() { Err(io::Error::other("preview read canceled")) } else { self.inner.read(buf) };
        result.inspect_err(|err| {
            if err.kind() != io::ErrorKind::Interrupted {
                self.error = Some(err.to_string());
            }
        })
    }
}

fn thumbnail_from_reader(reader: impl Read, max_file: u64, max_w: f64, max_h: f64, stop: impl Fn() -> bool) -> Result<Picture> {
    let mut input = PreviewReader { inner: reader, stop, error: None }.take(max_file);
    let png = vectorcraft_format::preview_from_reader(BufReader::new(&mut input), PREVIEW_CAPS);
    if let Some(message) = input.get_mut().error.take() {
        return Err(QuickLookError::Read(message));
    }
    let png = match png {
        Err(FormatError::TooBig) => return Err(QuickLookError::ReadLimit),
        Err(_) if input.limit() == 0 => return Err(QuickLookError::ReadLimit),
        result => result?.ok_or(QuickLookError::NoPreview)?,
    };
    scaled(decode_png(&png, MAX_EMBEDDED_SIDE)?, max_w, max_h)
}

fn finder_png(path: &Path) -> Result<Vec<u8>> {
    let mut input = open_regular(path)?.take(FINDER_INPUT_LIMIT);
    let png = vectorcraft_format::preview_from_reader(BufReader::new(&mut input), FINDER_CAPS);
    match png {
        Err(FormatError::TooBig) => Err(QuickLookError::FinderReadLimit),
        Err(_) if input.limit() == 0 => Err(QuickLookError::FinderReadLimit),
        result => result?.ok_or(QuickLookError::NoPreview),
    }
}

/// Finder's thumbnail, read within Finder's I/O and decoding budgets.
pub fn finder_thumbnail(path: &Path, max_w: f64, max_h: f64) -> Result<Picture> {
    let png = finder_png(path)?;
    scaled(decode_png(&png, FINDER_IMAGE_SIDE)?, max_w, max_h)
}

/// The PNG and dimensions to give Quick Look after bounded decoding has validated it.
pub struct Preview {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Finder's Space-bar preview, subject to the same I/O and decoding budgets as thumbnails.
pub fn finder_preview(path: &Path) -> Result<Preview> {
    let png = finder_png(path)?;
    let img = decode_png(&png, FINDER_IMAGE_SIDE)?;
    Ok(Preview { png, width: img.width(), height: img.height() })
}

#[cfg(test)]
mod tests;
