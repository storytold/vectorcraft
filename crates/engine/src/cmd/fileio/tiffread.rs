//! TIFF files as the image they are shown as.

use vectorcraft_doc::cmyk::tiff_is_rgb;
use vectorcraft_doc::named_space::named_rgb_space;
use vectorcraft_doc::tiff_parts::shown_parts;

use super::super::Result;
use super::reader::{Reading, Source};
use super::{FileBytes, RasterImage};

/// Reads the image of a TIFF file. The pixels of the other images in a file on disk are
/// not read ([`shown_parts`]). A file that has to be read whole goes into one buffer, which the
/// image shares when it keeps the file as it is.
pub(super) fn read(file: Source<'_>, reading: &Reading<'_>) -> Result<RasterImage> {
    match shown_parts(file)? {
        Some(parts) => decoded(FileBytes::Borrowed(&parts), reading),
        None => decoded(FileBytes::whole(file)?, reading),
    }
}

fn decoded(file: FileBytes<'_>, reading: &Reading<'_>) -> Result<RasterImage> {
    let img = file.raster_image()?;
    reading.stores_rgb.set(Some(untagged_rgb(file.bytes())));
    Ok(img)
}

/// Whether the TIFF file `bytes` stores the image it is shown as in RGB ([`tiff_is_rgb`]) and its EXIF data
/// doesn't say that the numbers are sRGB ([`named_rgb_space`]). Doesn't look for an ICC profile.
pub(super) fn untagged_rgb(bytes: &[u8]) -> bool {
    tiff_is_rgb(bytes) && named_rgb_space(bytes).is_none()
}
