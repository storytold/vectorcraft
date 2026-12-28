//! A large file is read in chunks, and a format's limits hold for one chunk: [`Source::chunks`] gives the
//! chunks, [`Chunks`] what the limits allow all of them together, and [`need_memory`] and [`need_disk`]
//! the error of a computer without room for the next one.

use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;

use super::{Source, SourceError};
use crate::cancel;

/// Memory that stays free beside what a chunk takes ([`need_memory`]).
pub const SPARE_MEMORY: u64 = 512 << 20;

/// How many chunks a file is read in. A format's limit for one chunk times this is what the whole file
/// may ask for, so a small file that asks for more than its size explains is still refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunks(u64);

impl Default for Chunks {
    /// One chunk.
    fn default() -> Self {
        Self(1)
    }
}

impl Chunks {
    /// The chunks of at most `limit` bytes that a file of `len` bytes is read in: at least one, and always
    /// one in the web app, whose limits hold for the whole file.
    pub fn of(len: u64, limit: u64) -> Self {
        if cfg!(target_family = "wasm") { Self::default() } else { Self(len.div_ceil(limit.max(1)).max(1)) }
    }

    /// The most that all the chunks may take of something of which one chunk may take `limit`.
    pub fn most(self, limit: u64) -> u64 {
        limit.saturating_mul(self.0)
    }

    /// [`Self::most`] for a count.
    pub fn count(self, limit: usize) -> usize {
        usize::try_from(self.most(limit as u64)).unwrap_or(usize::MAX)
    }
}

impl<'a> Source<'a> {
    /// The file in chunks of `limit` bytes, the last one shorter. A chunk of a file on disk is read when it
    /// is asked for; the iterator ends after an error, which a cancel gives too.
    pub fn chunks(self, limit: usize) -> impl Iterator<Item = Result<Cow<'a, [u8]>, SourceError>> {
        let limit = limit.max(1) as u64;
        let mut at = 0;
        std::iter::from_fn(move || {
            let left = self.len().checked_sub(at).filter(|left| *left > 0)?;
            let len = left.min(limit);
            let chunk = self.chunk_at(at, len);
            at = if chunk.is_ok() { at + len } else { self.len() };
            Some(chunk)
        })
    }

    /// The `len` bytes at `at`, which the file holds: those of a file in memory are not copied.
    fn chunk_at(self, at: u64, len: u64) -> Result<Cow<'a, [u8]>, SourceError> {
        if let Self::File(_) = self {
            return self.read_at(at, len)?.map(Cow::Owned).ok_or(SourceError::Changed);
        }
        cancel::check()?;
        let range = usize::try_from(at).ok().zip(usize::try_from(at.saturating_add(len)).ok());
        range.and_then(|(from, to)| self.head().get(from..to)).map(Cow::Borrowed).ok_or(SourceError::Changed)
    }
}

/// Reads the memory a program can still take, in bytes; `None` where it isn't known.
type ReadMemory = fn() -> Option<u64>;

static FREE: OnceLock<ReadMemory> = OnceLock::new();

/// Has [`free_memory`] ask `read`. An app calls this as it starts; later calls are ignored.
pub fn follow_free_memory(read: ReadMemory) {
    // A second call finds the reader set, and keeps it.
    let _set = FREE.set(read);
}

/// The memory that can still be taken, in bytes. `None` where it isn't known: without
/// [`follow_free_memory`], on systems whose free memory isn't read, and in the web app.
pub fn free_memory() -> Option<u64> {
    #[cfg(any(test, feature = "image-room"))]
    if let Some(free) = TEST_FREE.get() {
        return Some(free);
    }
    FREE.get().and_then(|read| read())
}

/// Fails with [`SourceError::Memory`] when `bytes` more, with [`SPARE_MEMORY`] beside them, don't fit in the
/// free memory. Where the free memory isn't known, only a failed allocation says that it ran out.
pub fn need_memory(bytes: u64) -> Result<(), SourceError> {
    match free_memory() {
        Some(free) if free < bytes.saturating_add(SPARE_MEMORY) => Err(SourceError::Memory),
        _ => Ok(()),
    }
}

/// Fails with [`SourceError::Disk`] when the disk of the folder `dir` has less than `bytes` free. A disk
/// that can't be asked passes, and a failed write says that it is full.
pub fn need_disk(dir: &Path, bytes: u64) -> Result<(), SourceError> {
    match free_disk(dir) {
        Some(free) if free < bytes => Err(SourceError::Disk),
        _ => Ok(()),
    }
}

/// The free bytes on the disk of the folder `dir`, when it can be asked.
fn free_disk(dir: &Path) -> Option<u64> {
    #[cfg(any(test, feature = "image-room"))]
    if let Some(free) = TEST_DISK.get() {
        return Some(free);
    }
    #[cfg(any(unix, windows))]
    return fs4::available_space(dir).ok();
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

#[cfg(any(test, feature = "image-room"))]
thread_local! {
    static TEST_FREE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    static TEST_DISK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// What `f` gives when `memory` bytes of memory and `disk` bytes of any disk are free on this thread (`None`:
/// what the computer has), for tests (the `image-room` feature, dev-dependencies only).
#[cfg(any(test, feature = "image-room"))]
#[doc(hidden)]
pub fn with_free<T>(memory: Option<u64>, disk: Option<u64>, f: impl FnOnce() -> T) -> T {
    struct Outer(Option<u64>, Option<u64>);
    impl Drop for Outer {
        fn drop(&mut self) {
            TEST_FREE.set(self.0);
            TEST_DISK.set(self.1);
        }
    }
    let _outer = Outer(TEST_FREE.replace(memory), TEST_DISK.replace(disk));
    f()
}

#[cfg(test)]
mod tests {
    use super::super::OpenFile;
    use super::*;
    use crate::cancel::{CancelToken, scope};

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_limit_holds_for_each_chunk_of_a_file() {
        const LIMIT: u64 = 512 << 20;
        let nodes = |len| Chunks::of(len, LIMIT).count(2_000_000);
        assert_eq!([0, 1, LIMIT].map(nodes), [2_000_000; 3], "one chunk keeps the limit");
        assert_eq!([LIMIT + 1, 6 * LIMIT].map(nodes), [4_000_000, 12_000_000]);
        assert_eq!(Chunks::of(u64::MAX, 1).most(8), u64::MAX);
        assert_eq!(Chunks::of(3, 0).most(8), 24, "a limit of nothing is read as one byte");
    }

    #[test]
    fn a_file_is_given_in_chunks_up_to_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        let bytes: Vec<u8> = (0..=255).cycle().take(1000).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        for source in [Source::Borrowed(&bytes), Source::File(&file)] {
            let chunks: Vec<_> = source.chunks(300).map(Result::unwrap).collect();
            assert_eq!(chunks.iter().map(|c| c.len()).collect::<Vec<_>>(), [300, 300, 300, 100]);
            assert_eq!(chunks.concat(), bytes);
            assert_eq!(source.chunks(1000).count(), 1);
        }
        assert_eq!(Source::Borrowed(b"").chunks(300).count(), 0);
    }

    #[test]
    fn a_canceled_read_ends_the_chunks() {
        let token = CancelToken::new();
        let read: Vec<_> = scope(&token, None, || Source::Borrowed(b"abcd").chunks(1).inspect(|_| token.cancel()).collect());
        assert!(matches!(read.as_slice(), [Ok(first), Err(SourceError::Cancelled)] if first.as_ref() == b"a"), "{read:?}");
    }

    #[test]
    fn the_error_names_what_ran_out() {
        let dir = std::env::temp_dir();
        with_free(Some(SPARE_MEMORY + 10), Some(10), || {
            assert!(need_memory(10).is_ok() && need_disk(&dir, 10).is_ok());
            let (memory, disk) = (need_memory(11).unwrap_err(), need_disk(&dir, 11).unwrap_err());
            assert!(matches!(memory, SourceError::Memory) && memory.to_string().contains("memory"), "{memory}");
            assert!(matches!(disk, SourceError::Disk) && disk.to_string().contains("disk space"), "{disk}");
        });
    }
}
