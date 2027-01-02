//! The readers of files other apps write that need no session: a file's bytes become an image, art or
//! a document. `vectorcraft-engine`'s Open, Place and Links commands call them and re-export the
//! modules that other crates use (`vectorcraft_engine::cmd::fileio`).
//!
//! - `load`: an image file as an image a document keeps, in the formats its `reads_kind` lists.
//! - `psdread`: PSD and PSB files' merged image; `psdlayers`, `psdvector`, `psdcomps` and
//!   `psdslices`: their layers, vector masks, layer comps and slices; `psdsource`: such a file, in
//!   memory or read in parts from disk.
//! - `pcraftread`: `.pcraft` documents as one image.
//! - `pcxread`, `pxrread`, `tgaread`, `jp2read`, `jxlread`, `heifread`, `avifread`: one image format
//!   each; `boxparts`: the parts of a JPEG XL, JPEG 2000, HEIF or AVIF file that its decoder needs.
//! - `in_order`: BMP, Targa, PCX and Pixar files on disk, read a part at a time.
//! - `by_rows`: images past the memory one image may take, a band of rows at a time; `bmpread`: those of
//!   BMP files.
//! - `large_tiff`: TIFF images past the memory one image may take, a group of strips or tiles at a time.
//! - `ranges`: the shared source of a file, as the Affinity and `.pcraft` readers take it.
//! - `ppi`: the resolution an image file declares; `pngtext`: a PNG's text.
//! - `affinity`: Affinity documents; `freehand`: FreeHand drawings.
//! - `cdr`: `.cdr` drawings of versions 1 to 27 and `.cdt` templates, and `.cmx` files with 32-bit
//!   coordinates.
//! - `blend_depth`: the blends an import nests deeper than a document keeps.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod affinity;
#[cfg(any(test, all(feature = "avif", not(target_arch = "wasm32"))))]
mod avifbox;
pub mod avifread;
mod blend_depth;
mod bmpread;
mod boxparts;
mod by_rows;
pub mod cdr;
mod cut_short;
pub mod freehand;
pub mod heifread;
pub mod in_order;
pub mod jp2read;
pub mod jxlread;
mod large_tiff;
pub mod load;
pub mod pcraftread;
pub mod pcxread;
pub mod pngtext;
pub mod ppi;
pub mod psdcomps;
pub mod psdlayers;
pub mod psdread;
pub mod psdslices;
pub mod psdsource;
mod psdvector;
pub mod pxrread;
mod ranges;
#[cfg(feature = "test-access")]
pub mod test_access;
pub mod tgaread;
mod window;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_avifread;
#[cfg(test)]
mod tests_boxparts;
#[cfg(test)]
mod tests_by_rows;
#[cfg(test)]
mod tests_cdr;
#[cfg(test)]
mod tests_freehand;
// Clippy takes a module as tests, which may unwrap, only with a plain `cfg(test)`.
#[cfg(test)]
#[cfg(feature = "heif")]
mod tests_heifread;
#[cfg(test)]
mod tests_jp2read;
#[cfg(test)]
mod tests_jxlread;
#[cfg(test)]
mod tests_pcraftread;
#[cfg(test)]
mod tests_psdlayers;
#[cfg(test)]
mod tests_psdread;
#[cfg(test)]
mod tests_raster;
#[cfg(test)]
mod tests_tiffbmp;

#[cfg(test)]
use load::MAX_RASTER_ALLOC;
use vectorcraft_doc::MAX_COORD;
use vectorcraft_engine_base::{EngineError, MAX_ARTBOARDS, Result};
#[cfg(test)]
use vectorcraft_zip as zip;
