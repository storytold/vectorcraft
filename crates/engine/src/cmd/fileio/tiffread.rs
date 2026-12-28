//! TIFF files as documents of the image they are shown as.

use vectorcraft_doc::cmyk::tiff_is_rgb;
use vectorcraft_doc::tiff_parts::shown_parts;
use vectorcraft_import::load::image_doc;

use super::super::Result;
use super::load::file_name;
use super::reader::{Read, Reading, Source};
use super::{FileBytes, RasterImage};

/// Reads a TIFF file as a document of its image. The pixels of the other images in a file on disk are
/// not read ([`shown_parts`]). A file that has to be read whole goes into one buffer, which the
/// document's image shares when it keeps the file as it is.
pub(super) fn read(file: Source<'_>, reading: &Reading<'_>) -> Result<Read> {
    let mut img = match shown_parts(file)? {
        Some(parts) => decoded(FileBytes::Borrowed(&parts), reading)?,
        None => decoded(FileBytes::whole(file)?, reading)?,
    };
    let warnings = img.note.take().into_iter().collect();
    Ok(Read { doc: image_doc(&file_name(reading.name), img)?, warnings, native: None })
}

fn decoded(file: FileBytes<'_>, reading: &Reading<'_>) -> Result<RasterImage> {
    let img = file.raster_image()?;
    reading.icc_left_out.set(img.icc_left_out);
    reading.stores_rgb.set(Some(tiff_is_rgb(file.bytes())));
    Ok(img)
}
