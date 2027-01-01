//! The readers of plain text, RTF and Word files, whose text File → Place and File → Open set as area
//! type. They need no session: a file becomes a [`text::Story`], which [`text::area_text`] sets in a
//! frame.
//!
//! - `files`: how much of a file on disk they read.
//! - `limits`: what a file of a given length may hold.
//! - `text`: plain text (Text Import Options), and the text object of a story.
//! - `rtf`: RTF files.
//! - `docx`: Word documents; `doc`: Word 97-2003 documents.
//! - `pictures`: the pictures in a Word document's text. The engine reads the metafiles among them
//!   ([`pictures::Readers`]) and places them all as symbols.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::Paint;
use vectorcraft_engine_base::{DOC_EXTS, DOCX_EXTS, EngineError, Format, RTF_EXTS, Result, TEXT_EXTS, bad, extension, file_name};
use vectorcraft_import::ppi::pt_per_px;

mod cells;
pub mod doc;
pub mod docx;
mod files;
mod limits;
pub mod pictures;
pub mod rtf;
mod stories;
pub mod text;

#[cfg(test)]
mod tests;
