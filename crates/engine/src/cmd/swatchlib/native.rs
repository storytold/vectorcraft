//! The part of a `.vcswatches` file that holds a library's pattern swatches: a document with their
//! patterns and with everything the tiles use, and with graph designs when the library was copied from
//! a document that has them.

use std::collections::HashSet;

use vectorcraft_color::palette_io::{self, PaletteFormat};
use vectorcraft_color::{Paint, Swatch, SwatchLibrary};
use vectorcraft_doc::Document;

use super::super::clipboard::resources::swatch_library_document;
use super::super::fileio::decode_native_file;
use super::super::links::with_previews_apart;
use super::{LibraryWithDocument, Result, bad};

/// The note about a library file whose pattern swatches can't all be read.
pub const UNREAD_PATTERNS: &str = "the library file is damaged: pattern swatches or graph designs in it could not be read";

/// The pattern that `w` paints with, when it is a pattern swatch.
pub(super) fn pattern_of(w: &Swatch) -> Option<&str> {
    match &w.paint {
        Paint::Pattern { pattern, .. } => Some(pattern.as_str()),
        _ => None,
    }
}

/// The names of `d`'s patterns.
pub(super) fn pattern_names(d: &Document) -> HashSet<&str> {
    d.patterns.iter().map(|p| p.name.as_str()).collect()
}

/// The bytes of a `.vcswatches` file with `lib`, whose patterns are in `src`, for command `cmd`. With
/// `designs`, the file holds the graph designs of `src` too. A pattern swatch whose pattern `src` lacks
/// is left out.
pub(super) fn encode(src: &Document, lib: &SwatchLibrary, designs: bool, cmd: &str) -> Result<Vec<u8>> {
    let held = pattern_names(src);
    let used: HashSet<&str> = lib.iter().filter_map(pattern_of).collect();
    let designs = designs && !src.graph_designs.is_empty();
    if !designs && used.is_disjoint(&held) {
        return palette_io::write(lib, PaletteFormat::Native).map_err(|e| bad(cmd, e));
    }
    // In the order of the document, so that the same library gives the same file.
    let patterns: Vec<&str> = src.patterns.iter().map(|p| p.name.as_str()).filter(|p| used.contains(p)).collect();
    let (doc, profiles) = swatch_library_document(src, &patterns, designs).map_err(|e| bad(cmd, e.to_string()))?;
    let doc = with_previews_apart(&doc);
    let options = vectorcraft_format::SaveOptions { compress: true, version: vectorcraft_format::version_for(&doc), profiles, ..Default::default() };
    let bytes = vectorcraft_format::save_with(&doc, &options).map_err(|e| bad(cmd, e.to_string()))?;
    let document = vectorcraft_format::base64_encode(&bytes);
    drop(bytes);
    if used.is_subset(&held) {
        return Ok(palette_io::write_native(lib, Some(&document)));
    }
    let mut lib = lib.clone();
    let keep = |w: &Swatch| pattern_of(w).is_none_or(|p| held.contains(p));
    lib.swatches.retain(keep);
    lib.groups.iter_mut().for_each(|g| g.swatches.retain(keep));
    Ok(palette_io::write_native(&lib, Some(&document)))
}

/// Read the bytes of a library file with its pattern swatches and the document that holds their
/// patterns. What is damaged in that part is left out with a note, and the rest of the library loads.
pub(super) fn read(bytes: &[u8], stem: &str) -> std::result::Result<LibraryWithDocument<SwatchLibrary>, String> {
    let mut parts = palette_io::read_parts(bytes, stem)?;
    let (mut damaged, mut notes) = (parts.damaged, vec![]);
    let doc = match parts.document.take().map(|document| read_document(&document)) {
        Some(Ok((doc, warnings))) => {
            notes = warnings;
            Some(doc)
        }
        Some(Err(why)) => {
            log::warn!("The patterns of a swatch library can't be read: {why}");
            damaged = true;
            None
        }
        None => None,
    };
    let held = doc.as_ref().map(pattern_names).unwrap_or_default();
    let (lib, missing) = parts.into_library(|pattern| held.contains(pattern));
    if damaged || missing {
        notes.insert(0, UNREAD_PATTERNS.to_string());
    }
    Ok(LibraryWithDocument { lib, notes, doc })
}

/// The document that the Base64 text `document` holds, with the color profiles and the fonts it
/// carries, and the warnings of reading it.
fn read_document(document: &str) -> std::result::Result<(Document, Vec<String>), String> {
    let bytes = vectorcraft_format::base64_decode(document).ok_or("bad Base64")?;
    let read = || -> std::result::Result<_, String> {
        let (mut doc, _, mut warnings) = decode_native_file(&bytes).map_err(|e| e.to_string())?;
        warnings.extend(vectorcraft_text::FontDb::global().bind_document_file_fonts(&mut doc));
        Ok((doc, warnings))
    };
    crate::guard::catch_panic(read).flatten()
}
