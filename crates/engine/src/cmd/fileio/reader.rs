//! What reads the files of a format, which every format names ([`super::Format::reader`]).
//!
//! Formats with a [`Reader::Source`] reader can take the parts they need from a shared [`Source`].
//! The source checks for cancellation, reports progress, and detects changes to files on disk.
//! Library load commands read the whole file before decoding it.

use std::sync::Arc;

use vectorcraft_doc::Document;
pub use vectorcraft_doc::source::{OpenFile, Source};

use super::super::Result;
use super::{LoadOptions, load, trimmed};

/// Reads a file from the shared source.
/// The dispatcher calls [`Source::finish`] after the reader returns, even if the read failed.
pub type ReadSource = fn(Source<'_>, &Reading<'_>) -> Result<Read>;

/// How the files of a format are read.
#[derive(Clone, Copy, Debug)]
pub enum Reader {
    /// By a function that takes the parts it needs from the shared source. New formats use this one.
    Source(ReadSource),
    /// From one buffer that holds the whole file. For the formats on the closed list of
    /// `cargo xtask test-lint`, which only gets shorter.
    WholeFile,
    /// By the importer plug-in of the format, which is handed the whole file, or reads the parts it
    /// needs when its manifest sets `readsParts` ([`super::importer::takes_parts`]).
    Plugin,
    /// Not at all: the format is only written.
    ExportOnly,
}

impl Reader {
    /// Whether the reader takes the parts of the file it needs, so a file on disk can stay there.
    pub(super) fn takes_parts(self) -> bool {
        matches!(self, Self::Source(_))
    }
}

/// What a reader is told about the read, besides its file.
///
/// The read runs in the [`vectorcraft_doc::cancel`] scope of its caller. The source checks it and
/// reports the bytes read; a reader that computes for long calls [`vectorcraft_doc::cancel::check`]
/// itself.
#[derive(Clone, Copy, Debug)]
pub struct Reading<'a> {
    /// The file's name or path.
    pub name: &'a str,
    /// The options of `document.open`.
    pub options: &'a LoadOptions,
}

/// A document as its reader read it.
#[derive(Debug)]
pub struct Read {
    /// The decoded document.
    pub doc: Document,
    /// What the reader left out or changed.
    pub warnings: Vec<String>,
    /// What a native file says about itself.
    pub native: Option<Native>,
}

/// What a native file says about itself.
#[derive(Clone, Copy, Debug)]
pub struct Native {
    /// It was saved for apps that read PDF.
    pub pdf_compatible: bool,
    /// It carries a preview.
    pub has_preview: bool,
    /// It is of an older version or name, and saving it writes today's format.
    pub old: bool,
}

/// A file to open: its bytes, or the file on disk, for a format whose reader takes parts of it.
#[derive(Debug)]
pub enum FileInput {
    /// The whole file in memory.
    Bytes(Arc<Vec<u8>>),
    /// An open file on disk that can be read in parts.
    File(OpenFile),
}

impl From<Vec<u8>> for FileInput {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Bytes(Arc::new(bytes))
    }
}

impl From<Arc<Vec<u8>>> for FileInput {
    fn from(bytes: Arc<Vec<u8>>) -> Self {
        Self::Bytes(bytes)
    }
}

impl From<OpenFile> for FileInput {
    fn from(file: OpenFile) -> Self {
        Self::File(file)
    }
}

impl FileInput {
    /// All the bytes of a file in memory, the first ones of a file on disk ([`Source::head`]).
    pub(super) fn head(&self) -> &[u8] {
        match self {
            Self::Bytes(bytes) => bytes,
            Self::File(file) => file.head(),
        }
    }

    /// Runs `read` on the file, bytes in memory shared with what keeps them ([`trimmed`]).
    pub(super) fn read<T>(self, read: impl FnOnce(Source<'_>) -> T) -> T {
        match self {
            Self::Bytes(bytes) => read(Source::Shared(&trimmed(bytes))),
            Self::File(file) => read(Source::File(&file)),
        }
    }
}

/// Whether the file `name`, which starts with `head`, opens with `document.open`'s params `p` through
/// a built-in reader that takes parts of it, so its caller can leave it on disk
/// ([`FileInput::File`]). `false` for a file that import options, an importer plug-in or the text
/// readers may take: those are handed the whole file, except by an importer that
/// [`imports_in_parts`].
pub fn opens_in_parts(name: &str, head: &[u8], p: &serde_json::Value) -> bool {
    !load::gives_import_options(p) && !crate::cmd::place::opens_as_text(name, head) && load::read_in_parts(name, head).is_some()
}

/// Whether the file `name` of `len` bytes, which starts with `head`, opens with `document.open`'s
/// params `p` through an importer plug-in whose manifest sets `readsParts`, so its caller can leave it
/// on disk ([`FileInput::File`]). Without `importer` in `p`, a file of at most 64 KiB can stay on
/// disk because its first bytes contain the whole file. A file over 64 KiB and up to 128 MiB is
/// held in memory to check for a built-in format. Templates open without importers.
pub fn imports_in_parts(name: &str, head: &[u8], len: u64, p: &serde_json::Value) -> bool {
    super::importer::takes_parts(name, head, len, p)
}

/// [`input`] for `document.open`, which also leaves the file on disk for an importer that reads parts
/// of it ([`imports_in_parts`]).
pub(super) fn input_to_open(path: &str, p: &serde_json::Value, whole: impl FnOnce() -> Result<Vec<u8>>) -> Result<FileInput> {
    if super::importer::may_take_parts(path, p)
        && let Some(file) = super::access::open_document_file(path)?.filter(|file| imports_in_parts(path, file.head(), file.len(), p))
    {
        return Ok(file.into());
    }
    input(path, p, whole)
}

/// The file at `path` for a read with `document.open`'s params `p`: on disk when its reader takes
/// parts of it ([`opens_in_parts`]), otherwise as `whole` reads it. With import options, `whole`
/// runs first so it can check the importer's size limit before opening the file.
pub(super) fn input(path: &str, p: &serde_json::Value, whole: impl FnOnce() -> Result<Vec<u8>>) -> Result<FileInput> {
    if load::gives_import_options(p) {
        return whole().map(Into::into);
    }
    match super::access::open_document_file(path)?.filter(|file| opens_in_parts(path, file.head(), p)) {
        Some(file) => Ok(file.into()),
        None => whole().map(Into::into),
    }
}
