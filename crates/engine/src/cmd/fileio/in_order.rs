//! The reader of the raster formats whose files are read in order: BMP, Targa, PCX and Pixar
//! pictures ([`vectorcraft_import::in_order`]).

use super::super::Result;
use super::RasterImage;
use super::reader::{Reading, Source};

/// Reads the image of a file.
pub(super) fn read(file: Source<'_>, _: &Reading<'_>) -> Result<RasterImage> {
    vectorcraft_import::in_order::image(file)
}
