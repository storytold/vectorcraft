//! A reader of an [`OpenFile`] for a decoder that has to own its input.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, OnceLock};

use super::{OpenFile, SourceError};

/// The most bytes read at a time.
const AHEAD: usize = 64 << 10;

/// Reads an [`OpenFile`] through a handle of its own, so it can outlive that file.
///
/// Its reads check for a cancel and count towards the progress of the file, as those of a
/// [`super::SourceReader`] do, and its errors turn back into a [`SourceError`] in the same way. Small
/// reads that follow each other are answered from one larger read of the file. The [`super::Source`]
/// it came from still has to be finished.
#[derive(Debug)]
pub struct DetachedReader {
    file: OpenFile,
    at: u64,
    /// The bytes read last, and where they start.
    buffer: Vec<u8>,
    buffer_at: u64,
}

impl OpenFile {
    /// A reader of the file from its start that doesn't borrow it.
    pub fn detached(&self) -> Result<DetachedReader, SourceError> {
        let file = Self {
            file: self.file.try_clone()?,
            path: self.path.clone(),
            version: self.version,
            head: Vec::new(),
            whole: OnceLock::new(),
            read: Arc::clone(&self.read),
            failed: Arc::clone(&self.failed),
        };
        Ok(DetachedReader { file, at: 0, buffer: Vec::new(), buffer_at: 0 })
    }
}

impl DetachedReader {
    /// The bytes held from the current place on; empty when none are.
    fn held(&self) -> &[u8] {
        let from = self.at.checked_sub(self.buffer_at).and_then(|from| usize::try_from(from).ok());
        from.and_then(|from| self.buffer.get(from..)).unwrap_or_default()
    }
}

impl Read for DetachedReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let left = self.file.len().saturating_sub(self.at);
        if left == 0 || out.is_empty() {
            return Ok(0);
        }
        if self.held().is_empty() {
            // Scattered reads take only what is asked for.
            let follows = self.at == self.buffer_at + self.buffer.len() as u64;
            let len = if follows { AHEAD } else { out.len().min(AHEAD) };
            self.buffer = self.file.read_vec(self.at, left.min(len as u64)).map_err(io::Error::other)?;
            self.buffer_at = self.at;
        } else {
            crate::cancel::check().map_err(|error| io::Error::other(SourceError::from(error)))?;
        }
        let held = self.held();
        let n = held.len().min(out.len());
        if let (Some(out), Some(held)) = (out.get_mut(..n), held.get(..n)) {
            out.copy_from_slice(held);
        }
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for DetachedReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.file.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek outside the range of offsets"))?;
        Ok(self.at)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::super::HEAD;
    use super::*;
    use crate::cancel::{CancelToken, ProgressSink, scope};

    /// An open file of `len` bytes in a folder of its own, and its bytes.
    fn open(len: usize) -> (tempfile::TempDir, OpenFile, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.bin");
        let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        (dir, file, bytes)
    }

    #[test]
    fn a_detached_reader_outlives_the_open_file_and_reads_the_same_bytes() {
        let (_dir, file, bytes) = open(AHEAD * 3 + 5);
        let mut reader = file.detached().unwrap();
        drop(file);
        let mut all = vec![];
        reader.read_to_end(&mut all).unwrap();
        assert_eq!(all, bytes);
        for at in [AHEAD * 2 + 7, 3, bytes.len() - 4] {
            let mut part = [0; 4];
            reader.seek(SeekFrom::Start(at as u64)).unwrap();
            reader.read_exact(&mut part).unwrap();
            assert_eq!(part, bytes[at..at + 4], "4 bytes at {at}");
        }
        assert_eq!(reader.read(&mut [0; 4]).unwrap(), 0, "at the end");
        let last = bytes.len() as u64 - 1;
        assert_eq!(reader.seek(SeekFrom::End(-1)).unwrap(), last);
        assert!(reader.seek(SeekFrom::Current(-(bytes.len() as i64))).is_err());
        assert_eq!(reader.stream_position().unwrap(), last);
        reader.seek(SeekFrom::Start(u64::MAX)).unwrap();
        assert!(reader.seek(SeekFrom::Current(1)).is_err());
        assert_eq!(reader.stream_position().unwrap(), u64::MAX);
        reader.seek(SeekFrom::End(9)).unwrap();
        assert_eq!(reader.read(&mut [0; 4]).unwrap(), 0, "past the end");
    }

    /// Scattered reads read only the bytes asked for, and small ones in order read ahead.
    #[test]
    fn a_detached_reader_reads_ahead_only_in_order() {
        let (_dir, file, _) = open(HEAD * 4);
        let mut reader = file.detached().unwrap();
        let read = |file: &OpenFile| file.read.load(std::sync::atomic::Ordering::Relaxed);
        let start = read(&file);
        let mut part = [0; 512];
        for at in [HEAD * 3, HEAD, HEAD * 2] {
            reader.seek(SeekFrom::Start(at as u64)).unwrap();
            reader.read_exact(&mut part).unwrap();
        }
        assert_eq!(read(&file) - start, 3 * 512);
        reader.read_exact(&mut part).unwrap();
        reader.read_exact(&mut part).unwrap();
        assert_eq!(read(&file) - start, 3 * 512 + AHEAD as u64);
    }

    #[test]
    fn a_detached_reader_stops_for_a_cancel_with_bytes_buffered() {
        let (_dir, file, _) = open(AHEAD);
        let mut reader = file.detached().unwrap();
        let token = CancelToken::new();
        scope(&token, None, || {
            let mut part = [0; 4];
            reader.read_exact(&mut part).unwrap();
            assert!(!reader.held().is_empty());
            token.cancel();
            let error = reader.read(&mut part).unwrap_err();
            assert!(matches!(SourceError::from(error), SourceError::Cancelled));
        });
    }

    #[test]
    fn a_detached_reader_stops_for_a_cancel_and_for_a_file_cut_short() {
        let (dir, file, _) = open(HEAD * 2);
        let token = CancelToken::new();
        let reported = Rc::new(Cell::new(0));
        let seen = Rc::clone(&reported);
        let sink: ProgressSink = Rc::new(move |done, _, _| seen.set(done));
        let mut reader = file.detached().unwrap();
        scope(&token, Some(sink), || {
            io::copy(&mut reader, &mut io::sink()).unwrap();
            assert_eq!(reported.get(), file.len(), "its reads are the file's progress");
            token.cancel();
            reader.seek(SeekFrom::Start(0)).unwrap();
            let error = reader.read(&mut [0; 4]).unwrap_err();
            assert!(matches!(SourceError::from(error), SourceError::Cancelled));
        });
        std::fs::File::options().write(true).open(dir.path().join("art.bin")).unwrap().set_len(0).unwrap();
        let error = reader.read(&mut [0; 4]).unwrap_err();
        assert!(matches!(SourceError::from(error), SourceError::Changed));
    }
}
