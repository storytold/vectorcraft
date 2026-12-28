//! What reads the files of a format, which every format names ([`super::Format::reader`]).
//!
//! Formats with a [`Reader::Source`] reader can take the parts they need from a shared [`Source`].
//! The source checks for cancellation, reports progress, and detects changes to files on disk.
//! A placed document that stays linked holds its whole file, so that file is read whole.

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
    /// By the importer plug-in of the format, which is handed the whole file.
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
/// a reader that takes parts of it, so its caller can leave it on disk ([`FileInput::File`]). `false`
/// for a named importer plug-in, linked pages, or a text reader, which need the whole file.
pub fn opens_in_parts(name: &str, head: &[u8], p: &serde_json::Value) -> bool {
    !needs_whole(p) && !crate::cmd::place::opens_as_text(name, head) && load::read_in_parts(name, head).is_some()
}

/// Whether `p` names an importer plug-in or asks for linked pages that hold the whole file.
fn needs_whole(p: &serde_json::Value) -> bool {
    p.get("importer").is_some_and(|id| !id.is_null()) || p.get("linkPages").and_then(serde_json::Value::as_bool) == Some(true)
}

/// The file at `path` for a read with `document.open`'s params `p`: on disk when its reader takes
/// parts of it ([`opens_in_parts`]), otherwise as `whole` reads it. `whole` runs first for a named
/// importer or linked pages. This lets an importer check its size limit before opening the file.
pub(super) fn input(path: &str, p: &serde_json::Value, whole: impl FnOnce() -> Result<Vec<u8>>) -> Result<FileInput> {
    if needs_whole(p) {
        return whole().map(Into::into);
    }
    match in_parts(path, p)? {
        Some(file) => Ok(file.into()),
        None => whole().map(Into::into),
    }
}

/// The file at `path` on disk, when a read with `document.open`'s params `p` takes parts of it
/// ([`opens_in_parts`]). `None` also for one that can't be opened, which a read of the whole file
/// reports.
pub(super) fn in_parts(path: &str, p: &serde_json::Value) -> Result<Option<OpenFile>> {
    Ok(super::access::open_document_file(path)?.filter(|file| opens_in_parts(path, file.head(), p)))
}

/// Runs `read` on the library file at `path`: on disk when it is a document whose reader takes parts of
/// it, whatever its name, else all of it. A file of more than `max` bytes is an error.
pub(crate) fn read_library_file<T>(path: &str, max: Option<usize>, read: impl FnOnce(Source<'_>) -> Result<T>) -> Result<T> {
    let open = || match super::access::open_document_file(path)?.filter(|file| load::read_in_parts(path, file.head()).is_some()) {
        Some(file) => Ok(FileInput::from(file)),
        None => super::read_document_file(path).map(FileInput::from),
    };
    let file = match max {
        Some(max) => super::with_read_limit(max, open),
        None => open(),
    };
    file?.read(read)
}
