//! Affinity and `.pcraft` files, which list their parts and pack each one on its own. Their
//! readers take the parts they need, not the whole file.

use vectorcraft_import::load::image_doc;

use super::super::Result;
use super::load::importing_drawing;
use super::reader::{Read, Reading, Source};
use super::{affinity, file_name, pcraftread};

/// Reads an Affinity document, or its embedded preview when only that reads.
pub(super) fn read_affinity(file: Source<'_>, reading: &Reading<'_>) -> Result<Read> {
    let mut inks = None;
    let import = || affinity::import(&file_name(reading.name), file);
    let read = importing_drawing(&mut inks, reading.through, import)?;
    Ok(Read { inks, preview_only: read.preview_only, ..Read::of(read.doc, read.warnings) })
}

/// Reads a `.pcraft` document as its full-size image, combined layers, or preview.
/// Adds a warning when the selected preview and canvas differ in size.
pub(super) fn read_pcraft(file: Source<'_>, reading: &Reading<'_>) -> Result<Read> {
    let (mut img, untagged_rgb) = pcraftread::image_of(file)?;
    // A profile named in the manifest suppresses the missing-profile prompt.
    // An embedded image profile can still trigger a mismatch prompt.
    reading.stores_rgb.set(Some(untagged_rgb));
    reading.icc_left_out.set(img.icc_left_out);
    img.blob = crate::cmd::links::readable_and_kept(img.blob, true, false)?;
    let note = img.note.take();
    Ok(Read::of(image_doc(&file_name(reading.name), img)?, note.into_iter().collect()))
}
