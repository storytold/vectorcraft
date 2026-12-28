//! The files that the readers take from a shared source: a small one whole, and a Word document's
//! container in parts.
//!
//! The ZIP and compound file readers don't tell a read that failed from a damaged file. [`Failed`]
//! keeps the reason, which a reader gives instead of what it made of the parts it got.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, PoisonError};

use craft_cfb::CompoundFile;
use vectorcraft_doc::source::{DetachedReader, Source, SourceError};
use vectorcraft_zip::{Archive, ReadError};

use super::text::MAX_TEXT;
use super::{Result, bad};

/// The first error of the reads of a file.
#[derive(Clone, Debug, Default)]
pub(super) struct Failed(Arc<Mutex<Option<SourceError>>>);

impl Failed {
    /// What `read` gives, or `None` when it fails. Nothing is read after a failure.
    fn keep<T>(&self, read: impl FnOnce() -> std::result::Result<T, SourceError>) -> Option<T> {
        let mut failed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if failed.is_some() {
            return None;
        }
        read().map_err(|e| *failed = Some(e)).ok()
    }

    /// The error of the read that failed.
    pub(super) fn check(&self) -> std::result::Result<(), SourceError> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take().map_or(Ok(()), Err)
    }
}

/// All the bytes of the text or RTF file `file`; `what` names its kind in the error for one that is
/// too large to place as type, which is not read.
pub(super) fn small<'a>(file: Source<'a>, what: &str, cmd: &str) -> Result<&'a [u8]> {
    if file.len() > MAX_TEXT as u64 {
        return Err(bad(cmd, format!("the {what} file is too large to place as type (at most {} MB)", MAX_TEXT >> 20)));
    }
    Ok(file.whole()?.head())
}

/// The ZIP archive `file`, with at most `max_files` files. A file on disk is read in parts, whose
/// first error goes to `failed`.
pub(super) fn archive<'a>(file: Source<'a>, max_files: usize, failed: &Failed) -> std::result::Result<Archive<'a>, ReadError> {
    if let Source::File(_) = file {
        let failed = failed.clone();
        let read = move |at: u64, len: usize| failed.keep(|| file.read_at(at, len as u64)).flatten();
        return Archive::open_parts(file.len(), read, max_files);
    }
    Archive::open(file.head(), max_files)
}

/// The compound file `file`. A file on disk is read in parts, whose first error goes to `failed`; one
/// whose header gives a size of its own for short streams is read whole, because the reader of parts
/// takes only the usual size.
pub(super) fn compound_file<'a>(file: Source<'a>, failed: &Failed) -> craft_cfb::Result<CompoundFile<'a>> {
    let usual = file.head().get(56..60) == Some(&craft_cfb::MINI_STREAM_CUTOFF.to_le_bytes());
    match file {
        Source::File(open) if usual => {
            let reader = failed.keep(|| open.detached()).ok_or(craft_cfb::Error::NotCfb)?;
            CompoundFile::open_reader(Watched { reader, failed: failed.clone() }, craft_cfb::Limits::default())
        }
        _ => CompoundFile::open(failed.keep(|| file.whole()).ok_or(craft_cfb::Error::NotCfb)?.head()),
    }
}

/// A reader whose first error goes to `failed`.
struct Watched {
    reader: DetachedReader,
    failed: Failed,
}

impl Read for Watched {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let Self { reader, failed } = self;
        failed.keep(|| reader.read(out).map_err(SourceError::from)).ok_or_else(|| io::ErrorKind::Other.into())
    }
}

impl Seek for Watched {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.reader.seek(to)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use std::rc::Rc;

    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::OpenFile;

    use super::*;
    use crate::tests::{READERS, compound_file as compound};
    use crate::{EngineError, doc, docx, rtf, text};

    /// The file `bytes` on disk, in a folder of its own.
    fn on_disk(bytes: &[u8]) -> (tempfile::TempDir, OpenFile) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.bin");
        std::fs::write(&path, bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        (dir, file)
    }

    /// Bytes no reader asks for, more than are read of a file to tell its format.
    const LEFT_OUT: usize = 1 << 20;

    fn document(text: &str) -> Vec<u8> {
        let xml = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
        );
        vectorcraft_zip::store(&[("word/embeddings/left-out.bin", vec![7; LEFT_OUT]), ("word/document.xml", xml.into_bytes())]).unwrap()
    }

    #[test]
    fn a_word_document_on_disk_is_read_in_parts() {
        let bytes = document("Minutes");
        let (_dir, file) = on_disk(&bytes);
        let source = Source::File(&file);
        assert!(docx::is_docx("minutes.bin", source).unwrap(), "its list of files tells");
        let (story, _) = docx::import(source, READERS, "test").unwrap();
        assert_eq!(story.plain_text().trim(), "Minutes");
        assert!(!file.is_held_whole());
    }

    #[test]
    fn a_read_failure_after_listing_a_word_document_is_kept() {
        let (dir, file) = on_disk(&document("Minutes"));
        let failed = Failed::default();
        let archive = archive(Source::File(&file), 8, &failed).unwrap();
        std::fs::OpenOptions::new().write(true).open(dir.path().join("file.bin")).unwrap().set_len(0).unwrap();
        assert!(archive.read("word/document.xml", 1024).is_err());
        assert!(matches!(failed.check(), Err(SourceError::Changed)));
    }

    #[test]
    fn a_compound_file_on_disk_gives_its_streams_in_parts() {
        let long: Vec<u8> = (0..100_000_u32).map(|i| (i % 251) as u8).collect();
        let bytes = compound(&[("WordDocument", &long), ("0Table", b"short"), ("Data", &vec![7; LEFT_OUT])]);
        let (_dir, file) = on_disk(&bytes);
        let source = Source::File(&file);
        assert!(doc::is_doc("memo.bin", source).unwrap(), "its streams tell");
        let failed = Failed::default();
        let found = compound_file(source, &failed).unwrap();
        assert_eq!(found.read_path("WordDocument").unwrap(), long);
        assert_eq!(found.read_path("0Table").unwrap(), b"short");
        assert!(!file.is_held_whole());

        // The reader of parts takes no other cutoff for short streams, which is 56 bytes into the header.
        let mut other = compound(&[("WordDocument", &long)]);
        other[56..60].copy_from_slice(&2048u32.to_le_bytes());
        let (_dir, file) = on_disk(&other);
        assert_eq!(compound_file(Source::File(&file), &failed).unwrap().read_path("WordDocument").unwrap(), long);
        assert!(file.is_held_whole());

        // A damaged file is not read again: the first of its sectors of the allocation table is past its end.
        let mut damaged = bytes;
        damaged[76..80].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        let (_dir, file) = on_disk(&damaged);
        assert!(compound_file(Source::File(&file), &failed).is_err());
        assert!(!file.is_held_whole());
        failed.check().unwrap();
    }

    /// A read that fails is not reported as a damaged document, nor as a file of another format.
    #[test]
    fn a_canceled_read_of_a_word_file_is_a_cancel() {
        let token = CancelToken::new();
        token.cancel();
        let (_dir, file) = on_disk(&document("Minutes"));
        let (_dir, compound) = on_disk(&compound(&[("WordDocument", &vec![7; LEFT_OUT])]));
        scope(&token, None, || {
            assert!(matches!(docx::is_docx("minutes.bin", Source::File(&file)), Err(SourceError::Cancelled)));
            assert!(matches!(docx::import(Source::File(&file), READERS, "test"), Err(EngineError::Cancelled)));
            assert!(matches!(doc::is_doc("memo.bin", Source::File(&compound)), Err(SourceError::Cancelled)));
            assert!(matches!(doc::import(Source::File(&compound), READERS, "test"), Err(EngineError::Cancelled)));
        });
    }

    #[test]
    fn a_text_or_rtf_file_that_is_too_large_is_not_read() {
        let mut bytes = br"{\rtf1 ".to_vec();
        bytes.resize(MAX_TEXT, b' ');
        let (_dir, most) = on_disk(&bytes);
        assert_eq!(rtf::bytes(Source::File(&most), "test").unwrap().len(), MAX_TEXT);
        bytes.push(b' ');
        let (_dir, file) = on_disk(&bytes);
        for error in [
            text::import(Source::File(&file), text::TextOptions::default(), "test").map(drop).unwrap_err(),
            rtf::bytes(Source::File(&file), "test").map(drop).unwrap_err(),
        ] {
            assert!(error.to_string().contains("too large to place as type"), "{error}");
        }
        assert!(!file.is_held_whole());
    }

    /// The first word of an RTF file is found after white space longer than the first bytes read of it.
    #[test]
    fn an_rtf_file_is_known_after_long_white_space() {
        let space = " \r\n".repeat(vectorcraft_doc::source::HEAD);
        for (rest, known) in [(r"{\rtf1 words}", true), ("words", false), ("", false), (r"{\rt", false)] {
            let bytes = format!("{space}{rest}").into_bytes();
            let (_dir, file) = on_disk(&bytes);
            assert_eq!(rtf::is_rtf(Source::File(&file)).unwrap(), known, "{rest}");
            assert_eq!(rtf::is_rtf(Source::Borrowed(&bytes)).unwrap(), known, "{rest}");
        }

        let mut bytes = vec![b' '; MAX_TEXT];
        bytes.extend_from_slice(br"{\rtf1 words}");
        let (_dir, file) = on_disk(&bytes);
        assert!(!rtf::is_rtf(Source::File(&file)).unwrap());
        assert!(!rtf::is_rtf(Source::Borrowed(&bytes)).unwrap());
    }

    #[test]
    fn a_canceled_search_for_an_rtf_header_returns_canceled() {
        // Leave white space after the first progress report.
        let mut bytes = vec![b' '; 2 << 20];
        bytes.extend_from_slice(br"{\rtf1 words}");
        let (_dir, file) = on_disk(&bytes);
        let token = CancelToken::new();
        let during_read = token.clone();
        let sink: ProgressSink = Rc::new(move |_, _, _| during_read.cancel());
        let found = scope(&token, Some(sink), || rtf::is_rtf(Source::File(&file)));
        assert!(matches!(found, Err(SourceError::Cancelled)));
    }
}
