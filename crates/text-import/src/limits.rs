//! The chunks a text, RTF or Word file is read in, which scale the limits on what it may hold.
//!
//! A limit on something a file has many of (paragraphs, runs, bytes of text) holds for each [`TEXT`]
//! bytes of the file, so a longer file may hold more, and a short one that asks for more than its length
//! explains is still refused. The bytes of a `.docx` document are those of its XML parts once unpacked.
//! What goes past one chunk's limit also needs the memory for the next chunk to be free: without it the file
//! keeps to what one chunk may have. What is past that is refused or left out as it is in a file of one chunk,
//! and the error of a file that is refused names the memory. In the web app a file is one chunk.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use vectorcraft_doc::source::{Chunks, SourceError, need_memory};

use super::text::MAX_TEXT;
use super::{EngineError, Result};

/// The bytes of a file in one chunk.
const TEXT: u64 = MAX_TEXT as u64;

/// The bytes of a `.docx` document in one chunk of its package, whose XML parts may each unpack to
/// [`super::docx::MAX_PART`].
const PACKED: u64 = 64 << 10;

/// The memory that the paragraphs, runs and characters of one chunk can take.
const CHUNK_MEMORY: u64 = 256 << 20;

/// The file being read.
#[derive(Clone, Copy, Debug, Default)]
struct Reading {
    /// The bytes of it that [`Chunks`] are counted of.
    bytes: u64,
    /// The chunks of its package that limit its files.
    package: Chunks,
    /// The chunks of its package that limit what its parts unpack to.
    unpacked: Chunks,
    /// The chunks past the first one whose memory was free when a limit was passed.
    granted: u64,
    /// There wasn't the memory for one more chunk of what the file is refused without ([`past`]).
    short: bool,
    /// There wasn't the memory for one more chunk of what can be left out ([`left_out`]).
    without: bool,
}

thread_local! {
    /// The file that this thread reads; one of no bytes while it reads none.
    static CURRENT: Cell<Reading> = Cell::new(Reading::default());
    /// The XML parts of the `.docx` document being read that are counted, by name in lowercase, with the
    /// bytes that each one unpacks to. None while there is no such document.
    static PARTS: RefCell<Option<HashMap<String, usize>>> = const { RefCell::new(None) };
}

/// What `f` gives for a file of `bytes` bytes. Its error is one of memory when more of that would have been
/// needed.
pub(crate) fn reading<T>(bytes: u64, f: impl FnOnce() -> Result<T>) -> Result<T> {
    within(Reading { bytes, ..Reading::default() }, None, f)
}

/// [`reading`] of a `.docx` document of `len` bytes, whose XML parts [`unpacked`] counts.
pub(crate) fn reading_package<T>(len: u64, f: impl FnOnce() -> Result<T>) -> Result<T> {
    within(Reading { package: Chunks::of(len, TEXT), unpacked: Chunks::of(len, PACKED), ..Reading::default() }, Some(HashMap::new()), f)
}

fn within<T>(reading: Reading, parts: Option<HashMap<String, usize>>, f: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Outer(Reading, Option<HashMap<String, usize>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            CURRENT.set(self.0);
            PARTS.replace(self.1.take());
        }
    }
    let _outer = Outer(CURRENT.replace(reading), PARTS.replace(parts));
    // A reader that goes on without what it had no memory for gives the file as it opens in one chunk.
    f().map_err(|e| if CURRENT.get().short && !matches!(e, EngineError::Cancelled) { SourceError::Memory.into() } else { e })
}

/// Counts the `bytes` of the XML part `name` of the `.docx` document being read, once however many times
/// the part is read.
pub(crate) fn unpacked(name: &str, bytes: usize) {
    // The package finds a part in any ASCII case.
    let first = PARTS.with_borrow_mut(|parts| parts.as_mut().is_some_and(|parts| parts.insert(name.to_ascii_lowercase(), bytes).is_none()));
    if first {
        let now = CURRENT.get();
        CURRENT.set(Reading { bytes: now.bytes.saturating_add(bytes as u64), ..now });
    }
}

/// The bytes that the XML part `name` of the `.docx` document being read unpacks to; None when it isn't one
/// that [`unpacked`] counted.
pub(crate) fn unpacked_size(name: &str) -> Option<usize> {
    PARTS.with_borrow(|parts| parts.as_ref()?.get(&name.to_ascii_lowercase()).copied())
}

/// The most of something that the file being read may have, of which one chunk may have `limit`.
pub(crate) fn count(limit: usize) -> usize {
    Chunks::of(CURRENT.get().bytes, TEXT).count(limit)
}

/// [`count`], or what the chunks whose memory was free may have once there wasn't the memory for one more.
pub(crate) fn allowed(limit: usize) -> usize {
    let now = CURRENT.get();
    let all = count(limit);
    if now.short || now.without { usize::try_from(now.granted).unwrap_or(usize::MAX).saturating_add(1).saturating_mul(limit).min(all) } else { all }
}

/// The most of something that the package of the `.docx` document being read may have, when [`TEXT`] bytes
/// of it may have `limit`.
pub(crate) fn packed(limit: usize) -> usize {
    CURRENT.get().package.count(limit)
}

/// The most bytes that the XML parts of the `.docx` document being read may unpack to, when those of one
/// chunk of its package may unpack to `limit`.
pub(crate) fn unpack(limit: usize) -> usize {
    CURRENT.get().unpacked.count(limit)
}

/// An error when `bytes` of memory are not free. The file keeps to one chunk from then on.
pub(crate) fn room(bytes: u64) -> std::result::Result<(), SourceError> {
    need_memory(bytes).inspect_err(|_| CURRENT.set(Reading { short: true, ..CURRENT.get() }))
}

/// Whether `used` of something is too much for the file being read, of which one chunk may have `limit`:
/// it is more than all the chunks may have, or there isn't the memory for the chunks it fills.
pub(crate) fn past(used: usize, limit: usize) -> bool {
    beyond(used, limit, room)
}

/// [`past`] for what a file may go without: when there isn't the memory, the file still opens, with what is
/// past the limit left out. The memory isn't asked for again then, and what the file is refused without still
/// asks for its own.
pub(crate) fn left_out(used: usize, limit: usize) -> bool {
    beyond(used, limit, |bytes| {
        let now = CURRENT.get();
        if now.without {
            return Err(SourceError::Memory);
        }
        need_memory(bytes).inspect_err(|_| CURRENT.set(Reading { without: true, ..now }))
    })
}

/// [`past`], where `ask` says whether bytes of memory are free.
fn beyond(used: usize, limit: usize, ask: fn(u64) -> std::result::Result<(), SourceError>) -> bool {
    if used <= limit {
        return false;
    }
    if used > count(limit) {
        return true;
    }
    let now = CURRENT.get();
    let further = (used.div_ceil(limit.max(1)) as u64).saturating_sub(1);
    if now.short || further <= now.granted {
        return now.short;
    }
    if ask((further - now.granted).saturating_mul(CHUNK_MEMORY)).is_err() {
        return true;
    }
    CURRENT.set(Reading { granted: further, ..now });
    false
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

    use super::*;

    const PLENTY: Option<u64> = Some(1 << 40);

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_limit_holds_for_each_chunk() {
        let past_in = |bytes: u64, used: usize| with_free(PLENTY, None, || reading(bytes, || Ok(past(used, 10))).unwrap());
        assert_eq!([10, 11].map(|used| past_in(TEXT, used)), [false, true]);
        assert_eq!([20, 21].map(|used| past_in(TEXT + 1, used)), [false, true]);
        // The bytes of a package are those of its parts.
        let parts = with_free(PLENTY, None, || {
            reading_package(PACKED + 1, || {
                let before = (count(10), unpack(10));
                unpacked("word/document.xml", MAX_TEXT);
                unpacked("word/Document.xml", MAX_TEXT);
                let again = (count(10), unpack(10));
                unpacked("word/styles.xml", 1);
                Ok([before, again, (count(10), unpack(10))])
            })
        });
        assert_eq!(parts.unwrap(), [(10, 20), (10, 20), (20, 20)]);
        let files = |len: u64| reading_package(len, || Ok(packed(10))).unwrap();
        assert_eq!([files(TEXT), files(TEXT + 1), packed(10)], [10, 20, 10]);
        unpacked("word/document.xml", 2 * MAX_TEXT);
        assert_eq!((count(10), unpack(10)), (10, 10), "outside a file");
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_further_chunk_needs_its_memory() {
        let read = |free: u64, used: &[usize]| {
            with_free(Some(free), None, || reading(4 * TEXT, || Ok(used.iter().map(|used| past(*used, 10)).collect::<Vec<_>>())))
        };
        let one = SPARE_MEMORY + CHUNK_MEMORY;
        assert_eq!(read(0, &[10]).unwrap(), [false], "the first chunk asks for none");
        assert_eq!(read(one, &[11, 20, 21]).unwrap(), [false; 3], "each further chunk asks once");
        assert_eq!(read(one - 1, &[11, 10]).unwrap(), [true, false], "a reader that goes on has what one chunk may have");
        assert_eq!(read(one, &[21]).unwrap(), [true], "two chunks at once ask for the memory of both");
        // The error of a reader that doesn't go on names the memory.
        let refused = |free: u64| {
            let read = || reading(4 * TEXT, || if past(11, 10) { Err(EngineError::Other("too many".into())) } else { Ok(()) });
            with_free(Some(free), None, read).map_err(|e| e.to_string())
        };
        assert_eq!([refused(one), refused(one - 1)], [Ok(()), Err(SourceError::Memory.to_string())]);
        let other = with_free(Some(one), None, || reading(TEXT, || Err::<(), _>(EngineError::Other("damaged".into()))));
        assert_eq!(other.unwrap_err().to_string(), "damaged");
        let canceled = || reading(4 * TEXT, || if past(11, 10) { Err(EngineError::Cancelled) } else { Ok(()) });
        assert!(matches!(with_free(Some(0), None, canceled), Err(EngineError::Cancelled)));
        // The next file starts afresh.
        assert_eq!(read(one, &[11]).unwrap(), [false]);
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn what_a_file_may_go_without_is_left_out_when_memory_is_short() {
        let read = |free: u64, f: fn() -> Vec<bool>| with_free(Some(free), None, || reading(2 * TEXT, || Ok(f())));
        let one = SPARE_MEMORY + CHUNK_MEMORY;
        let optional = || [10, 11, 20, 21].map(|used| left_out(used, 10)).to_vec();
        assert_eq!(read(one, optional).unwrap(), [false, false, false, true]);
        assert_eq!(read(0, optional).unwrap(), [false, true, true, true], "the file is no error");
        // A chunk that was refused is not taken as free by what the file can't go without.
        assert_eq!(read(0, || vec![left_out(11, 10), past(11, 10)]).unwrap(), [true, true]);
        // What is left out asks once, and the rest of the file for itself.
        let again = with_free(Some(0), None, || {
            reading(2 * TEXT, || {
                let first = left_out(11, 10);
                Ok(with_free(Some(one), None, || [first, left_out(11, 10), past(11, 10)]))
            })
        });
        assert_eq!(again.unwrap(), [true, true, false]);
    }

    /// The most that a warning gives is what the file had the memory for.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn the_most_allowed_is_that_of_the_chunks_with_free_memory() {
        let one = SPARE_MEMORY + CHUNK_MEMORY;
        let read = |free: u64, used: [usize; 2]| {
            with_free(Some(free), None, || {
                reading(4 * TEXT, || {
                    let out = used.map(|used| left_out(used, 10));
                    Ok((out, allowed(10)))
                })
            })
            .unwrap()
        };
        assert_eq!(read(0, [10, 11]), ([false, true], 10));
        assert_eq!(read(one, [20, 41]), ([false, true], 40), "past what all the chunks may have");
        assert_eq!(read(one, [20, 40]), ([false, true], 20), "two more chunks need the memory of both");
    }
}
