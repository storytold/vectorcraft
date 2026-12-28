//! The reader of the raster formats whose files are read in order: BMP, Targa, PCX and Pixar
//! pictures ([`vectorcraft_import::in_order`]).

use vectorcraft_import::load::image_doc;

use super::super::Result;
use super::file_name;
use super::reader::{Read, Reading, Source};

/// Reads the image of a file into a document of its size.
pub(super) fn read(file: Source<'_>, reading: &Reading<'_>) -> Result<Read> {
    let mut img = vectorcraft_import::in_order::image(file)?;
    let note = img.note.take();
    Ok(Read { doc: image_doc(&file_name(reading.name), img)?, warnings: note.into_iter().collect(), native: None })
}
