//! Bounded, read-only extraction of embedded previews for Finder's Quick Look extensions.
//! Both providers use the save's PNG without loading the document.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use vectorcraft_format::{FormatError, ReadCaps};

/// Largest file the extensions read (bytes on disk); a larger one keeps the document icon.
pub const MAX_FILE: u64 = 512 << 20;
/// Largest side of a thumbnail in pixels, whatever Finder asks for.
pub const MAX_THUMBNAIL_SIDE: u32 = 2048;
/// Largest side of an embedded preview the extensions decode (VectorCraft writes at most
/// [`vectorcraft_format::PREVIEW_SIDE`]; other writers may differ).
pub const MAX_EMBEDDED_SIDE: u32 = 4096;
/// Allocation limit for PNG decoding and for converting decoded pixels to RGBA8.
const MAX_DECODE_ALLOC: u64 = 64 << 20;
/// Quick Look's limits on the JSON and on the data after it when the preview is stored there.
/// Finder asks for thumbnails of every file it shows, so each part is capped at 256 MiB.
pub const PREVIEW_CAPS: ReadCaps = ReadCaps { json: 256 << 20, blobs: 256 << 20 };

/// Why the extensions have nothing to show for a file (Quick Look then shows its icon).
#[derive(Debug, thiserror::Error)]
pub enum QuickLookError {
    #[error("can't read the file: {0}")]
    Read(String),
    #[error("the file is {} MB; Quick Look reads at most {} MB", .0 >> 20, MAX_FILE >> 20)]
    TooLarge(u64),
    #[error("the file exceeds Quick Look's preview limits ({} MiB of JSON or {} MiB of data after it when the preview is stored there)", PREVIEW_CAPS.json >> 20, PREVIEW_CAPS.blobs >> 20)]
    ReadLimit,
    #[error(transparent)]
    Format(#[from] FormatError),
    #[error("the file has no preview")]
    NoPreview,
    #[error("the embedded preview can't be read: {0}")]
    BadPreview(String),
    #[error("the document shows nothing")]
    Empty,
    #[error("internal Quick Look error")]
    Internal,
}
pub type Result<T> = std::result::Result<T, QuickLookError>;

/// Error codes the extensions report to Quick Look (`NSError` codes in their own domain).
impl QuickLookError {
    pub fn code(&self) -> isize {
        match self {
            Self::Read(_) => 1,
            Self::TooLarge(_) => 2,
            Self::Format(FormatError::TooNew(_)) => 3,
            Self::ReadLimit | Self::Format(FormatError::TooBig) => 4,
            Self::Format(_) => 5,
            Self::NoPreview => 6,
            Self::BadPreview(_) => 7,
            Self::Empty => 8,
            Self::Internal => 10,
        }
    }
}

/// The file at `path`, refused past `max` bytes (checked on the open file and while reading, so a
/// file that grows meanwhile is still capped).
pub fn read_file(path: &Path, max: u64) -> Result<Vec<u8>> {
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
    let len = metadata.len();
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

/// Finder's thumbnail of a native file: its embedded preview scaled to fit `max_w` × `max_h`
/// pixels. The document isn't read.
pub fn thumbnail(bytes: &[u8], max_w: f64, max_h: f64) -> Result<Picture> {
    let (_, img) = embedded_preview(bytes)?;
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
fn decode_png(png: &[u8]) -> Result<image::DynamicImage> {
    let bad = |e: image::ImageError| QuickLookError::BadPreview(e.to_string());
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_EMBEDDED_SIDE);
    limits.max_image_height = Some(MAX_EMBEDDED_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    let img = reader.decode().map_err(bad)?;
    if img.width() == 0 || img.height() == 0 {
        return Err(QuickLookError::Empty);
    }
    Ok(img)
}

/// The saved PNG and its dimensions in pixels, after bounded validation.
pub struct Preview {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl Preview {
    /// The size Quick Look shows the preview at, in points: a preview larger than
    /// [`vectorcraft_format::PREVIEW_MAX`] pixels on its longer side (saved for Retina screens, up
    /// to [`vectorcraft_format::PREVIEW_SIDE`]) at two pixels a point, a smaller one at one pixel a
    /// point.
    pub fn points(&self) -> (f64, f64) {
        let per_point = if self.width.max(self.height) > vectorcraft_format::PREVIEW_MAX { 2.0 } else { 1.0 };
        (f64::from(self.width) / per_point, f64::from(self.height) / per_point)
    }
}

/// The Space-bar preview of a native file.
pub fn preview(bytes: &[u8]) -> Result<Preview> {
    let (png, image) = embedded_preview(bytes)?;
    Ok(Preview { png, width: image.width(), height: image.height() })
}

fn embedded_preview(bytes: &[u8]) -> Result<(Vec<u8>, image::DynamicImage)> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(QuickLookError::TooLarge(bytes.len() as u64));
    }
    let png = vectorcraft_format::preview_checked_within(bytes, PREVIEW_CAPS)
        .map_err(|e| match e {
            FormatError::TooBig => QuickLookError::ReadLimit,
            e => e.into(),
        })?
        .ok_or(QuickLookError::NoPreview)?;
    let image = decode_png(&png)?;
    Ok((png, image))
}

#[cfg(test)]
mod tests;
