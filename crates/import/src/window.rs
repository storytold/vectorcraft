//! A file read a few bytes at a time, from memory or from disk.

use std::borrow::Cow;
use std::io::Read as _;

use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{Source, SourceError};

/// The bytes read from disk at a time, after a jump and at most. A reader that uses what it is given
/// gets twice as many the next time, so one that jumps about in a file doesn't read all of it at
/// each jump.
const FIRST: usize = 4 << 10;
const MOST: usize = 1 << 20;

/// The part of a [`Source`] that a reader is at. It answers any range, and ranges in order read each
/// byte of a file on disk about once.
pub(crate) struct Window<'a> {
    source: Source<'a>,
    /// The bytes at hand: all of a file in memory.
    held: Cow<'a, [u8]>,
    /// Where they start in the file.
    at: u64,
    /// How many of them the reader took or passed.
    taken: usize,
    /// How often the source was read.
    #[cfg(test)]
    pub(crate) reads: usize,
}

impl<'a> Window<'a> {
    /// One at the start of `source`. It holds the source's first bytes and reads nothing until a range
    /// past them is asked for.
    pub(crate) fn new(source: Source<'a>) -> Self {
        Self {
            source,
            held: Cow::Borrowed(source.head()),
            at: 0,
            taken: 0,
            #[cfg(test)]
            reads: 0,
        }
    }

    /// Fills `out` with the bytes at `at`, which the file has. A range longer than [`FIRST`] is read
    /// straight into `out`.
    pub(crate) fn fill(&mut self, at: u64, out: &mut [u8]) -> Result<(), SourceError> {
        cancel::check()?;
        if out.len() <= FIRST
            && let Some(bytes) = self.get(at, out.len())?
        {
            out.copy_from_slice(bytes);
            return Ok(());
        }
        #[cfg(test)]
        {
            self.reads += 1;
        }
        Ok(self.source.reader(at).read_exact(out)?)
    }

    /// The size of the file.
    pub(crate) fn len(&self) -> u64 {
        self.source.len()
    }

    /// The `len` bytes at `at`; `None` when the file ends before them.
    pub(crate) fn get(&mut self, at: u64, len: usize) -> Result<Option<&[u8]>, SourceError> {
        let Some(end) = at.checked_add(len as u64).filter(|end| *end <= self.len()) else { return Ok(None) };
        if at < self.at || end > self.at + self.held.len() as u64 {
            self.read(at, len)?;
        }
        self.taken = self.taken.saturating_add(len);
        let from = usize::try_from(at - self.at).unwrap_or(usize::MAX);
        Ok(self.held.get(from..).and_then(|held| held.get(..len)))
    }

    /// The byte at `at`; `None` past the end of the file.
    pub(crate) fn byte(&mut self, at: u64) -> Result<Option<u8>, SourceError> {
        Ok(self.get(at, 1)?.and_then(|bytes| bytes.first().copied()))
    }

    /// The `N` bytes at `at`; `None` when the file ends before them.
    pub(crate) fn array<const N: usize>(&mut self, at: u64) -> Result<Option<[u8; N]>, SourceError> {
        Ok(self.get(at, N)?.and_then(|bytes| bytes.try_into().ok()))
    }

    /// Reads on at `at`: the `len` bytes there, which the file has, and some around them. It starts at
    /// a multiple of [`FIRST`], so ranges from the end of a file to its start read each byte about once
    /// too.
    fn read(&mut self, at: u64, len: usize) -> Result<(), SourceError> {
        let on = at >= self.at && self.taken.saturating_add(len) >= self.held.len();
        let step = if on { (self.held.len() * 2).clamp(FIRST, MOST) } else { FIRST };
        let before = at % FIRST as u64;
        let at = at - before;
        let n = (step as u64).max(before + len as u64).min(self.len() - at);
        #[cfg(test)]
        {
            self.reads += 1;
        }
        self.held = Cow::Owned(self.source.read_at(at, n)?.unwrap_or_default());
        // The bytes before the place count as taken, so a reader that goes on in order gets more.
        (self.at, self.taken) = (at, before as usize);
        Ok(())
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use vectorcraft_doc::cancel::CancelToken;
    use vectorcraft_doc::source::{HEAD, OpenFile};

    use super::*;

    /// A file on disk of `len` bytes that count up, and those bytes.
    fn file_of(len: usize) -> (tempfile::TempDir, OpenFile, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.bin");
        let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        (dir, OpenFile::open(&path).unwrap(), bytes)
    }

    #[test]
    fn a_window_gives_any_range_of_a_file_on_disk_and_in_memory() {
        let (_dir, file, bytes) = file_of(3 * HEAD);
        let end = bytes.len() as u64;
        for source in [Source::File(&file), Source::Borrowed(&bytes)] {
            let mut window = Window::new(source);
            // In the first bytes, across their end, near the end of the file, and back.
            for (at, len) in [(5, 10), (HEAD - 3, 9), (3 * HEAD - 4, 4), (HEAD + 7, HEAD), (0, 2)] {
                assert_eq!(window.get(at as u64, len).unwrap(), Some(&bytes[at..at + len]), "{len} bytes at {at}");
            }
            assert_eq!(window.byte(end - 1).unwrap(), bytes.last().copied());
            assert_eq!(window.byte(end).unwrap(), None);
            assert_eq!(window.array::<4>(end - 3).unwrap(), None);
            assert_eq!(window.get(u64::MAX, 2).unwrap(), None);
        }
    }

    #[test]
    fn fill_copies_short_and_long_ranges() {
        let (_dir, file, bytes) = file_of(3 * HEAD);
        let mut window = Window::new(Source::File(&file));
        for (at, len) in [(HEAD - 3, 9), (2 * HEAD + 7, FIRST + 1)] {
            let mut out = vec![0; len];
            window.fill(at as u64, &mut out).unwrap();
            assert_eq!(out, bytes[at..at + len], "{len} bytes at {at}");
        }
    }

    #[test]
    fn fill_checks_cancellation_for_held_bytes() {
        let (_dir, file, _) = file_of(2 * HEAD);
        let mut window = Window::new(Source::File(&file));
        let token = CancelToken::new();
        token.cancel();
        let mut out = [0; 4];
        let error = cancel::scope(&token, None, || window.fill(5, &mut out)).unwrap_err();
        assert!(matches!(error, SourceError::Cancelled), "{error:?}");
        assert_eq!(out, [0; 4]);
    }

    #[test]
    fn fill_reports_a_shortened_file_as_changed() {
        let (dir, file, _) = file_of(2 * HEAD);
        let mut window = Window::new(Source::File(&file));
        std::fs::OpenOptions::new().write(true).open(dir.path().join("art.bin")).unwrap().set_len((HEAD + 8) as u64).unwrap();
        for len in [8, FIRST + 1] {
            let mut out = vec![0; len];
            let error = window.fill((HEAD + 4) as u64, &mut out).unwrap_err();
            assert!(matches!(error, SourceError::Changed), "{error:?}");
        }
    }

    /// Bytes taken in order are read in a few large steps, and a jump reads a few bytes at the place it
    /// goes to.
    #[test]
    fn a_window_reads_little_more_than_what_is_taken() {
        let (_dir, file, _) = file_of(8 << 20);
        // The places the window reads at, each with the number of bytes it reads there, when 1 KB is
        // taken at each of `places`.
        let reads = |places: &mut dyn Iterator<Item = u64>| {
            let mut window = Window::new(Source::File(&file));
            let mut reads = vec![(window.at, window.held.len())];
            for at in places {
                assert!(window.get(at, 1 << 10).unwrap().is_some());
                if reads.last().is_some_and(|(last, _)| *last != window.at) {
                    reads.push((window.at, window.held.len()));
                }
            }
            reads
        };
        let in_order = reads(&mut (0..file.len()).step_by(1 << 10));
        assert_eq!(in_order.iter().map(|(_, len)| *len as u64).sum::<u64>(), file.len());
        assert!(in_order.len() < 16, "{} reads in order", in_order.len());
        // Ranges that cross the end of what is held.
        let crossing = reads(&mut (5..file.len() - (1 << 10)).step_by(1 << 10));
        assert!(crossing.len() < 16, "{} reads in order", crossing.len());

        let backward = reads(&mut (1..=file.len() >> 10).map(|i| file.len() - (i << 10)));
        assert_eq!(backward.iter().map(|(_, len)| *len as u64).sum::<u64>(), file.len() + HEAD as u64, "the first bytes are read twice");

        let jumps = reads(&mut (0..64).map(|i| ((i * 37 + 1) % 64) << 17));
        assert_eq!(jumps.len(), 65, "the first bytes, and one read for each jump");
        assert_eq!(jumps.iter().skip(1).map(|(_, len)| *len).max(), Some(FIRST));
    }
}
