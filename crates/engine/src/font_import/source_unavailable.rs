//! Font sources in a WebAssembly build without the `material-archives` feature, which has no ZIP
//! reader: a ZIP archive gives an error, and there is never a source to import.

use super::{FontGlyph, GlyphSheet, vertical};
use crate::font_export::{Features, GlyphMetrics, KerningClasses};
use craft_geom::BezPath;
use std::collections::BTreeMap;
use std::iter::Empty;

const UNAVAILABLE: &str = "Editable font sources require the material-archives feature on this target.";

/// Import limitations of a font source, which this build never reads.
pub(super) const LIMITATIONS: &str = "";

/// A font source. This build has none.
pub(super) enum FontSource {}

/// See `source.rs`.
pub(super) struct ReadSource {
    pub font: FontSource,
    pub sha256: String,
    pub size: usize,
}

pub(super) fn from_archive(bytes: &[u8]) -> Option<Result<ReadSource, String>> {
    let archive = bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06");
    archive.then(|| Err(UNAVAILABLE.into()))
}

pub(super) fn folder(_: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    None
}

pub(super) fn read_folder(_: &str) -> Result<ReadSource, String> {
    Err(UNAVAILABLE.into())
}

pub(super) fn characters(source: &FontSource, _: usize) -> (Vec<char>, bool) {
    match *source {}
}

pub(super) fn unencoded(source: &FontSource) -> Vec<String> {
    match *source {}
}

pub(super) fn glyph_of(source: &FontSource, _: char) -> Option<&str> {
    match *source {}
}

pub(super) fn picture(source: &FontSource, _: &str) -> Result<Option<BezPath>, String> {
    match *source {}
}

pub(super) fn draws(source: &FontSource, _: &FontGlyph) -> bool {
    match *source {}
}

pub(super) fn glyphs(source: &FontSource) -> Empty<FontGlyph> {
    match *source {}
}

pub(super) fn names(source: &FontSource) -> (Option<String>, Option<String>) {
    match *source {}
}

/// The chosen glyphs of a font source. This build has none.
pub(super) struct SourcePart<'a>(&'a FontSource);

pub(super) fn read<'a>(source: &'a FontSource, _: &str, _: &[String], _: &mut usize, _: &mut String) -> Result<SourcePart<'a>, String> {
    Ok(SourcePart(source))
}

impl SourcePart<'_> {
    pub(super) fn heights(&self) -> Empty<(f64, f64)> {
        match *self.0 {}
    }

    pub(super) fn ascender(&self) -> f64 {
        match *self.0 {}
    }

    pub(super) fn vertical_lines(&self) -> Option<(f64, Option<f64>)> {
        match *self.0 {}
    }

    pub(super) fn family(&self) -> String {
        match *self.0 {}
    }

    pub(super) fn fs_type(&self) -> u16 {
        match *self.0 {}
    }

    pub(super) fn misplaced(&self, _: f64, _: &str) -> Option<String> {
        match *self.0 {}
    }

    pub(super) fn place(&mut self, _: &mut GlyphSheet, _: &mut BTreeMap<char, GlyphMetrics>, _: &mut vertical::Import) -> Result<(), String> {
        match *self.0 {}
    }

    pub(super) fn kern(&self, _: &mut String, _: &mut KerningClasses) -> Result<(), String> {
        match *self.0 {}
    }

    pub(super) fn describe(&self, _: &mut Features, _: u16) {
        match *self.0 {}
    }
}
