//! [`Source::chunks`] reads a file in chunks. Readers can use [`Chunks`] to scale selected limits
//! by chunk count and [`need_memory`] and [`need_disk`] to check room for the next chunk.

use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;

use super::{Source, SourceError};
use crate::cancel;

/// Memory that stays free beside what a chunk takes ([`need_memory`]).
pub const SPARE_MEMORY: u64 = 512 << 20;

/// The bytes of a file of art that one chunk's limits hold for ([`Chunks::of_art`]).
const ART_CHUNK: u64 = 64 << 20;

#[cfg(not(any(test, feature = "image-room")))]
const fn art_chunk() -> u64 {
    ART_CHUNK
}

#[cfg(any(test, feature = "image-room"))]
fn art_chunk() -> u64 {
    TEST_ART_CHUNK.get()
}

/// How many times [`Room`] checks the free memory for as many things as one chunk may make.
const MEMORY_CHECKS: usize = 8;

/// The memory for what a file makes past the limit of one chunk. The free memory is checked before each
/// eighth of that limit.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    /// The most that one chunk may make.
    limit: usize,
    /// About the memory that each takes, in bytes.
    each: u64,
    /// The eighths past `limit` that memory was found for.
    checked: usize,
    full: bool,
}

impl Room {
    /// Room for things that take about `each` bytes, of which one chunk may make `limit`.
    pub const fn new(limit: usize, each: u64) -> Self {
        Self { limit, each, checked: 0, full: false }
    }

    /// Fails with [`SourceError::Memory`] when `made` things are past the limit of one chunk and there is no
    /// memory for the eighths not checked yet ([`need_memory`]), and on every call after that.
    pub fn check(&mut self, made: usize) -> Result<(), SourceError> {
        let step = (self.limit / MEMORY_CHECKS).max(1);
        let past = made.saturating_sub(self.limit).div_ceil(step);
        if past > self.checked && !self.full {
            let things = (past - self.checked).saturating_mul(step) as u64;
            self.full = need_memory(self.each.saturating_mul(things)).is_err();
            self.checked = past;
        }
        if self.full { Err(SourceError::Memory) } else { Ok(()) }
    }

    /// Whether [`Self::check`] found no memory.
    pub const fn is_full(&self) -> bool {
        self.full
    }
}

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
    /// one in the web app. A zero `limit` is treated as one byte on native builds.
    pub fn of(len: u64, limit: u64) -> Self {
        if cfg!(target_family = "wasm") { Self::default() } else { Self(len.div_ceil(limit.max(1)).max(1)) }
    }

    /// The chunks of [`ART_CHUNK`] bytes that a file with `len` bytes of art is read in. It is one where
    /// [`free_memory`] isn't known, as [`Room`] can't check the memory for more there.
    pub fn of_art(len: u64) -> Self {
        let chunks = Self::of(len, art_chunk());
        if chunks == Self::default() || free_memory().is_some() { chunks } else { Self::default() }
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
    /// is asked for. A zero `limit` yields one-byte chunks. The iterator ends after an error or cancellation.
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

/// Requires known free memory for `bytes` and the [`SPARE_MEMORY`] reserve.
pub fn need_memory(bytes: u64) -> Result<(), SourceError> {
    match free_memory() {
        Some(free) if free >= bytes.saturating_add(SPARE_MEMORY) => Ok(()),
        _ => Err(SourceError::Memory),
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
    static TEST_ART_CHUNK: std::cell::Cell<u64> = const { std::cell::Cell::new(ART_CHUNK) };
}

/// What `f` gives when [`Chunks::of_art`] takes chunks of `len` bytes on this thread, for tests (the
/// `image-room` feature, dev-dependencies only).
#[cfg(any(test, feature = "image-room"))]
#[doc(hidden)]
pub fn with_art_chunk<T>(len: u64, f: impl FnOnce() -> T) -> T {
    struct Outer(u64);
    impl Drop for Outer {
        fn drop(&mut self) {
            TEST_ART_CHUNK.set(self.0);
        }
    }
    let _outer = Outer(TEST_ART_CHUNK.replace(len));
    f()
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

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn art_is_one_chunk_where_the_free_memory_is_not_known() {
        let count = |free| with_free(free, None, || with_art_chunk(10, || Chunks::of_art(21).count(1)));
        assert_eq!([count(Some(0)), count(None)], [3, 1]);
    }

    #[test]
    fn what_is_past_one_chunk_needs_memory_for_each_eighth() {
        // Eighths of 2 things, 10 bytes each.
        let check = |room: &mut Room, free, made| with_free(Some(SPARE_MEMORY + free), None, || room.check(made).is_ok());
        let mut room = Room::new(16, 10);
        assert!(check(&mut room, 0, 16), "one chunk needs no look at the memory");
        assert!(check(&mut room, 20, 17));
        assert!(check(&mut room, 0, 18), "the eighth has been checked");
        assert!(!check(&mut room, 19, 19) && room.is_full());
        assert!(!check(&mut room, 20, 1), "a read that ran out stays so");
        for (free, fits) in [(59, false), (60, true)] {
            assert_eq!(check(&mut Room::new(16, 10), free, 22), fits, "three eighths at once, {free} bytes free");
        }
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
