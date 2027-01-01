//! What reads the files of a format, which every format names ([`super::Format::reader`]).
//!
//! Formats with a [`Reader::Source`] or [`Reader::Image`] reader can take the parts they need from a
//! shared [`Source`].
//! The source checks for cancellation, reports progress, and detects changes to files on disk.
//! A placed document that stays linked holds its whole file, so that file is read whole.

use std::cell::Cell;
use std::sync::Arc;

use vectorcraft_color::cms::Cms;
use vectorcraft_doc::Document;
pub use vectorcraft_doc::source::{OpenFile, Source};
use vectorcraft_doc::source_icc::InkSource;

use super::super::Result;
use super::psdlayers::ShapeColors;
use super::{LoadOptions, RasterImage, load, trimmed};

/// Reads a file from the shared source.
/// The dispatcher calls [`Source::finish`] after the reader returns, even if the read failed.
pub type ReadSource = fn(Source<'_>, &Reading<'_>) -> Result<Read>;

/// Reads the image of a raster image file from the shared source, as [`ReadSource`] reads a document.
/// File › Open makes a document of the image and File › Place places it.
pub type ReadImage = fn(Source<'_>, &Reading<'_>) -> Result<RasterImage>;

/// Takes the parts of a file on disk that a read with these options needs, as a smaller file of the same
/// format. `Ok(None)` requests the whole file. `Err` stops the read.
pub type TakeExcerpt = fn(Source<'_>, &Reading<'_>) -> Result<Option<Vec<u8>>>;

/// How the files of a format are read.
#[derive(Clone, Copy, Debug)]
pub enum Reader {
    /// By a function that takes the parts it needs from the shared source. New formats use this one.
    Source(ReadSource),
    /// By a function that takes the parts of a raster image file it needs from the shared source. The
    /// image opens as a document of its size, and is placed as it is. For formats with
    /// [`super::Format::raster`].
    Image(ReadImage),
    /// From one buffer: the parts of the file that the function takes from the shared source, or the
    /// whole file when it takes none. For a format whose decoder only reads a buffer.
    Excerpt(TakeExcerpt),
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
        matches!(self, Self::Source(_) | Self::Image(_) | Self::Excerpt(_))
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
    /// The color settings for the inks that become RGB in a file that opens as a document of its own.
    /// `None` for one read into another document, whose settings are the active ones.
    pub through: Option<&'a Arc<Cms>>,
    /// Set by the reader of a raster image whose file embeds an ICC profile that the image leaves out
    /// ([`super::RasterImage::icc_left_out`]).
    pub icc_left_out: &'a Cell<bool>,
    /// Set by the reader of a raster image that can tell whether the file stores RGB colors and doesn't
    /// say that they are sRGB. This decides whether File › Open asks about an image without a profile.
    pub stores_rgb: &'a Cell<Option<bool>>,
    /// Set by the reader of a layered raster image whose layers can't be read, so that its merged image
    /// came in.
    pub layers_unread: &'a Cell<bool>,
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
    /// The document is the native one that a file of another format carries.
    pub restored: bool,
    /// The settings of [`Reading::through`], when inks of the file became RGB with them.
    pub(crate) inks: Option<InkSource>,
    /// What an SVG says about itself. The default for a file of another format.
    pub(crate) svg: Svg,
    /// What an EPS or PostScript file says about itself.
    pub eps: Option<Eps>,
    /// The document only shows the file's embedded preview.
    pub preview_only: bool,
    /// The colors of a PSD or PSB file's solid color shapes, which the color policies act on.
    pub(crate) shapes: ShapeColors,
}

impl Read {
    /// `doc` as read from its file, with `warnings`, and nothing else to say about the file.
    pub(crate) fn of(doc: Document, warnings: Vec<String>) -> Self {
        Self {
            doc,
            warnings,
            native: None,
            restored: false,
            inks: None,
            svg: Svg::default(),
            eps: None,
            preview_only: false,
            shapes: ShapeColors::default(),
        }
    }
}

/// What an SVG says about itself.
#[derive(Debug, Default)]
pub(crate) struct Svg {
    /// Its root declares a physical size beside the native document it carries.
    pub(super) physical_size: bool,
    /// The placeholders for linked images that weren't read.
    pub(super) placeholders: Vec<vectorcraft_svg::LinkPlaceholder>,
}

/// What an EPS or PostScript file says about itself.
#[derive(Clone, Copy, Debug)]
pub struct Eps {
    /// The document shows the file's preview: its PostScript couldn't be read.
    pub preview: bool,
    /// The file carries an editing copy for other apps. Set only when the native document was restored.
    pub editable: bool,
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
/// a built-in reader that accepts the file on disk ([`FileInput::File`]). The reader can still read the
/// whole file, as with `pages: "all"`. Text and RTF readers check that a large file fits in the free memory
/// before they read it.
///
/// `false` for a named importer plug-in ([`imports_in_parts`] tells whether that one reads parts), linked
/// pages and a text file with import options other than `text`, which need the whole file, and for a file
/// of another format with the name of a text file. For a [`Reader::Excerpt`] reader, the caller leaves the file on
/// disk when `p` picks pages.
pub fn opens_in_parts(name: &str, head: &[u8], p: &serde_json::Value) -> bool {
    use crate::cmd::place::{opens_as_text, text_in_parts};
    if opens_as_text(name, head) {
        return !load::gives_options_besides_text(p) && text_in_parts(name, head);
    }
    match load::read_in_parts(name, head).map(|format| load::reader_of(format, head)) {
        Some(Reader::Excerpt(_)) => load::picks_pages(p),
        Some(_) => !needs_whole(p),
        None => false,
    }
}

/// Whether `p` names an importer plug-in or asks for linked pages that hold the whole file.
fn needs_whole(p: &serde_json::Value) -> bool {
    p.get("importer").is_some_and(|id| !id.is_null()) || p.get("linkPages").and_then(serde_json::Value::as_bool) == Some(true)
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

/// [`opens_in_parts`] for `file`, which also finds a file that only bytes past the first ones tell: a
/// zipped `.cdr` drawing by the directory at its end, and an HP-GL plot by the instructions after a long
/// prolog. `false` for such a file when its first bytes and its name alone would pick an importer
/// plug-in, which is asked first ([`imports_in_parts`]). Returns an error for cancellation, a changed
/// file, or a plot check that runs out of memory.
pub fn file_opens_in_parts(name: &str, file: &OpenFile, p: &serde_json::Value) -> Result<bool> {
    if opens_in_parts(name, file.head(), p) {
        return Ok(true);
    }
    if needs_whole(p) || crate::cmd::place::opens_as_text(name, file.head()) {
        return Ok(false);
    }
    // The first bytes alone would hand a file with an importer's extension to the importer, whose size
    // limit is checked before more of the file is read.
    Ok(super::importer::pick(name, file.head(), p)?.is_none() && load::past_head(name, file)?.is_some())
}

/// The file at `path` for a read with `document.open`'s params `p`: on disk when its reader accepts
/// it ([`file_opens_in_parts`]), otherwise as `whole` reads it. `whole` runs first for a named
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
/// ([`file_opens_in_parts`]). `None` also for one that can't be opened, which a read of the whole file
/// reports.
fn in_parts(path: &str, p: &serde_json::Value) -> Result<Option<OpenFile>> {
    match super::access::open_document_file(path)? {
        Some(file) if file_opens_in_parts(path, &file, p)? => Ok(Some(file)),
        _ => Ok(None),
    }
}

/// Runs `read` on the library file at `path`: on disk when it is a document whose reader takes parts of
/// it, whatever its name, else all of it. A file of more than `max` bytes is an error.
pub(crate) fn read_library_file<T>(path: &str, max: Option<usize>, read: impl FnOnce(Source<'_>) -> Result<T>) -> Result<T> {
    let open = || match super::access::open_document_file(path)? {
        Some(file) if load::format_in_parts(path, &file)?.is_some() => Ok(FileInput::from(file)),
        _ => super::read_document_file(path).map(FileInput::from),
    };
    let file = match max {
        Some(max) => super::with_read_limit(max, open),
        None => open(),
    };
    file?.read(read)
}
