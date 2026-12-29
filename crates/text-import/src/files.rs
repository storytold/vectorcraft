//! The files that the readers take from a shared source: a text or RTF file whole, and a Word
//! document's container in parts.
//!
//! The ZIP and compound file readers don't tell a read that failed from a damaged file. [`Failed`]
//! keeps the reason, which a reader gives instead of what it made of the parts it got.

use std::io::{self, Read, Seek, SeekFrom};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, PoisonError};

use craft_cfb::CompoundFile;
use vectorcraft_doc::source::{Chunks, DetachedReader, Source, SourceError, need_memory};
use vectorcraft_zip::{Archive, ReadError};

use super::doc::MAX_STREAM;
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

/// All the bytes of the text or RTF file `file`. One of more than [`MAX_TEXT`] bytes needs free memory
/// for them. In the web app it is an error, in which `what` names the kind of the file. Neither one is
/// read when it is refused.
pub(super) fn whole<'a>(file: Source<'a>, what: &str, cmd: &str) -> Result<&'a [u8]> {
    if file.len() > chunks(file).most(MAX_TEXT as u64) {
        return Err(bad(cmd, format!("the {what} file is too large to place as type (at most {} MB)", MAX_TEXT >> 20)));
    }
    Ok(held(file, MAX_TEXT)?.head())
}

/// The chunks of [`MAX_TEXT`] bytes of `file`.
pub(super) fn chunks(file: Source<'_>) -> Chunks {
    Chunks::of(file.len(), MAX_TEXT as u64)
}

/// `file` in memory. One on disk of more than `most` bytes needs free memory for them.
fn held(file: Source<'_>, most: usize) -> std::result::Result<Source<'_>, SourceError> {
    if let Source::File(open) = file
        && open.len() > most as u64
        && !open.is_held_whole()
    {
        need_memory(open.len())?;
    }
    file.whole()
}

/// The ZIP archive `file`. The index needs free memory past the first chunk's file count.
/// A file on disk is read in parts, whose first error goes to `failed`.
pub(super) fn archive<'a>(file: Source<'a>, counts: RangeInclusive<usize>, failed: &Failed) -> std::result::Result<Archive<'a>, ReadError> {
    let check = |count, bytes| {
        if count > *counts.start() && failed.keep(|| need_memory(bytes)).is_none() {
            return Err(ReadError::TooManyFiles);
        }
        Ok(())
    };
    if let Source::File(_) = file {
        let failed = failed.clone();
        let read = move |at: u64, len: usize| failed.keep(|| file.read_at(at, len as u64)).flatten();
        return Archive::open_parts_checked(file.len(), read, *counts.end(), check);
    }
    Archive::open_checked(file.head(), *counts.end(), check)
}

/// The compound file `file`. A file on disk is read in parts, whose first error goes to `failed`; one
/// whose header gives a size of its own for short streams is read whole, because the reader of parts
/// takes only the usual size. That needs free memory when it is longer than one chunk's stream may be
/// ([`MAX_STREAM`]).
///
/// The library's limits on a stream's bytes and on the number of directory entries hold for each chunk
/// of the file that is as long as the bytes one of them allows. More directory entries than one chunk
/// allows need free memory.
pub(super) fn compound_file<'a>(file: Source<'a>, failed: &Failed) -> craft_cfb::Result<CompoundFile<'a>> {
    /// The bytes of a directory entry.
    const ENTRY: u64 = 128;
    let one = craft_cfb::Limits::default();
    let entries = Chunks::of(file.len(), one.max_dir_entries as u64 * ENTRY).count(one.max_dir_entries);
    let room = entries == one.max_dir_entries || need_memory(file.len().saturating_mul(2)).is_ok();
    let limits = craft_cfb::Limits {
        max_stream_size: Chunks::of(file.len(), one.max_stream_size).most(one.max_stream_size),
        max_dir_entries: if room { entries } else { one.max_dir_entries },
    };
    let usual = file.head().get(56..60) == Some(&craft_cfb::MINI_STREAM_CUTOFF.to_le_bytes());
    match file {
        Source::File(open) if usual => CompoundFile::open_reader(Watched { reader: open.detached(), failed: failed.clone() }, limits),
        _ => CompoundFile::open_with(failed.keep(|| held(file, MAX_STREAM)).ok_or(craft_cfb::Error::NotCfb)?.head(), limits),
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
    use vectorcraft_doc::source::{OpenFile, SPARE_MEMORY, with_free};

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
        let zip64 = vectorcraft_zip::with_zip64_records(&bytes, 0).unwrap();
        for bytes in [bytes, zip64] {
            let (_dir, file) = on_disk(&bytes);
            let source = Source::File(&file);
            assert!(docx::is_docx("minutes.bin", source).unwrap(), "its list of files tells");
            let (story, _) = docx::import(source, READERS, "test").unwrap();
            assert_eq!(story.plain_text().trim(), "Minutes");
            assert!(!file.is_held_whole());
        }
    }

    #[test]
    fn a_read_failure_after_listing_a_word_document_is_kept() {
        let (dir, file) = on_disk(&document("Minutes"));
        let failed = Failed::default();
        let archive = archive(Source::File(&file), 8..=8, &failed).unwrap();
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
        // It asks for no memory, also when it is longer than one chunk of text.
        let mut other = compound(&[("WordDocument", &long), ("Data", &vec![7; MAX_TEXT + 1])]);
        other[56..60].copy_from_slice(&2048u32.to_le_bytes());
        let (_dir, file) = on_disk(&other);
        with_free(Some(0), None, || assert!(doc::is_doc("memo.bin", Source::File(&file)).unwrap()));
        // Longer than a stream of one chunk may be, it isn't read without the memory for it.
        let (dir, _) = on_disk(&other);
        let path = dir.path().join("file.bin");
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(MAX_STREAM as u64 + 1).unwrap();
        let file = OpenFile::open(&path).unwrap();
        with_free(Some(SPARE_MEMORY + 1), None, || {
            assert!(matches!(doc::is_doc("memo.bin", Source::File(&file)), Err(SourceError::Memory)));
            let error = doc::import(Source::File(&file), READERS, "test").err().map(|e| e.to_string());
            assert_eq!(error, Some(SourceError::Memory.to_string()));
        });
        assert!(!file.is_held_whole());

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
    fn rtf_detection_skips_whitespace_past_the_first_chunk() {
        let mut bytes = vec![b' '; MAX_TEXT + 1];
        bytes.extend_from_slice(br"{\rtf1 words}");
        let (_dir, file) = on_disk(&bytes);
        assert!(rtf::is_rtf(Source::Borrowed(&bytes)).unwrap());
        assert!(rtf::is_rtf(Source::File(&file)).unwrap());
        assert!(!file.is_held_whole());
    }

    /// A text or RTF file longer than one chunk opens as it does from memory, and isn't read when there
    /// isn't the memory for it.
    #[test]
    fn a_text_or_rtf_file_of_several_chunks_needs_its_memory() {
        let text = |file: Source<'_>| text::import(file, text::TextOptions::default(), "test").map_err(|e| e.to_string());
        let mut bytes = br"{\rtf1 ".to_vec();
        bytes.resize(MAX_TEXT, b' ');
        let (_dir, most) = on_disk(&bytes);
        with_free(Some(0), None, || {
            assert_eq!(rtf::bytes(Source::File(&most), "test").unwrap().len(), MAX_TEXT, "one chunk asks for no memory");
        });
        bytes.resize(2 * MAX_TEXT, b' ');
        bytes.extend_from_slice(b"end}");
        let (_dir, file) = on_disk(&bytes);
        with_free(Some(SPARE_MEMORY + 1), None, || {
            for error in [text(Source::File(&file)).unwrap_err(), rtf::bytes(Source::File(&file), "test").unwrap_err().to_string()] {
                assert_eq!(error, SourceError::Memory.to_string());
            }
        });
        assert!(!file.is_held_whole());
        with_free(Some(1 << 40), None, || {
            let read = text(Source::File(&file)).unwrap();
            assert_eq!((read.len(), read.ends_with(" end}")), (bytes.len(), true));
            assert_eq!(text(Source::Borrowed(&bytes)).unwrap(), read);
            let (story, _) = rtf::import(rtf::bytes(Source::File(&file), "test").unwrap(), "test").unwrap();
            assert!(story.plain_text().ends_with(" end"));
        });
    }

    /// The text of a file in memory needs memory too, and more of it for a file of many lines.
    #[test]
    fn the_text_of_several_chunks_needs_its_memory() {
        let import = |bytes: &[u8]| text::import(Source::Borrowed(bytes), text::TextOptions::default(), "test").map_err(|e| e.to_string());
        let (words, mut lines) = (vec![b'a'; MAX_TEXT + 1], vec![b'\n'; MAX_TEXT + 1]);
        let memory = Err(SourceError::Memory.to_string());
        let free = |copies| Some(SPARE_MEMORY + copies * words.len() as u64);
        with_free(free(4), None, || assert_eq!(import(&words), memory));
        with_free(free(6), None, || {
            assert_eq!(import(&words).map(|text| text.len()), Ok(words.len()));
            assert_eq!(import(&lines), memory);
        });
        with_free(Some(1 << 40), None, || assert_eq!(import(&lines), Ok(String::new())));
        // Each Windows-1252 byte decodes to a three-byte euro sign.
        lines.fill(0x80);
        let ansi = text::TextOptions { character_set: text::CharacterSet::Ansi, ..Default::default() };
        let expanded = || text::import(Source::Borrowed(&lines), ansi, "test").map_err(|e| e.to_string());
        with_free(free(10), None, || assert_eq!(expanded(), memory));
        with_free(free(24), None, || assert_eq!(expanded().map(|text| text.len()), Ok(3 * lines.len())));
        // Only its longest paragraph is set at once.
        let set =
            |text: String| with_free(Some(SPARE_MEMORY + (1 << 20)), None, || text::Story::plain(text).check_memory()).map_err(|e| e.to_string());
        assert_eq!(set("a".repeat(MAX_TEXT)), Ok(()), "one chunk asks for no memory");
        assert_eq!(set("€".repeat(MAX_TEXT)), Ok(()), "nor does one whose text takes three bytes a character");
        assert_eq!(set("a".repeat(MAX_TEXT + 1)), Err(SourceError::Memory.to_string()));
        assert_eq!(set("words\n".repeat(MAX_TEXT / 5)), Ok(()));
        // The markers of a short RTF file can make its text longer than that of one chunk.
        let one_chunk = |rtf: &[u8]| rtf::import(rtf, "test").unwrap().0.one_chunk;
        assert!(one_chunk(br"{\rtf1 words}"));
        with_free(Some(1 << 40), None, || assert!(!one_chunk(&[br"{\rtf1 ", &words[..], b"}"].concat())));
        let marked = text::Story { one_chunk: true, ..text::Story::plain("a".repeat(MAX_TEXT + 1)) };
        with_free(Some(0), None, || assert_eq!(marked.check_memory().map_err(|e| e.to_string()), Ok(())));
        // An RTF file of one paragraph in one formatting.
        let rtf = [br"{\rtf1 ", &words[..], b"}"].concat();
        let placed = |free: u64| with_free(Some(free), None, || rtf::import(&rtf, "test")).map(|(story, _)| story.plain_text().len());
        let copies = SPARE_MEMORY + text::COPIES * rtf.len() as u64;
        assert_eq!(placed(copies - 1).map_err(|e| e.to_string()), Err(SourceError::Memory.to_string()));
        assert_eq!(placed(1 << 40).unwrap(), words.len());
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
