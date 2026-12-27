//! Font sources in a WebAssembly build without the `material-archives` feature, which has no ZIP
//! reader: a ZIP archive gives an error, and there is never a source to import.

use vectorcraft_doc::Document;

const UNAVAILABLE: &str = "Editable font sources require the material-archives feature on this target.";

/// Import limitations of a font source, which this build never reads.
pub(super) const LIMITATIONS: &str = "";

/// A font source. This build has none.
pub(super) enum FontSource {}

/// See `source.rs`.
pub(super) struct ReadSource {
    pub font: FontSource,
    pub sha256: String,
}

pub(super) fn from_archive(bytes: &[u8]) -> Option<Result<ReadSource, String>> {
    let archive = bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06");
    archive.then(|| Err(UNAVAILABLE.into()))
}

pub(super) fn folder(_: &serde_json::Value) -> Option<&str> {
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

pub(super) fn import(source: &FontSource, _: &str, _: &[String]) -> Result<Document, String> {
    match *source {}
}
