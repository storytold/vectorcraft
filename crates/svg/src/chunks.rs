//! The chunks an SVG is read in, which scale the import's limits.
//!
//! The limits on what a whole drawing may expand to (elements, objects, copied styles, selector tests,
//! linked and embedded files) hold for each chunk of its text, so a longer drawing may expand to more, and
//! a short one that expands to more than its length explains is still refused. A chunk is [`TEXT`] bytes of
//! text, or as many elements as one chunk may expand to, whichever gives more chunks: a drawing is never
//! refused for the number of elements written in it. What goes past one chunk's limit on something kept in
//! memory also needs that memory to be free. In the web app a drawing is one chunk.
//!
//! The files a drawing links to add their own length to it ([`add_file`]), each file once, so a short drawing
//! that shows a long file gets the chunks of that file. The images embedded in a drawing are part of its text.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, SourceError, free_memory, need_memory};

use crate::SvgError;
use crate::import::MAX_SVG_ELEMENTS;

/// The most bytes of SVG text in one chunk.
const TEXT: u64 = 64 << 20;

/// The most bytes of an SVGZ file in one chunk, which may unpack to [`crate::MAX_SVGZ`].
pub(crate) const PACKED: u64 = 4 << 20;

/// The bytes a buffer may grow by between two looks at the free memory.
const STEP: u64 = 4 << 20;

thread_local! {
    /// The drawing that this thread imports; `None` while it imports none.
    static CURRENT: Cell<Option<Drawing>> = const { Cell::new(None) };
    /// The files counted in it ([`add_file`]), its own with them.
    static FILES: RefCell<HashSet<Arc<str>>> = RefCell::default();
    /// The remaining bytes from the last free memory check.
    static ALLOWANCE: Cell<u64> = const { Cell::new(0) };
    /// What the drawing was short of first ([`note_short`]).
    static SHORT: Cell<Option<Short>> = const { Cell::new(None) };
}

/// A limit that left something out of the drawing being imported.
#[derive(Clone, Copy)]
struct Short {
    /// The most that one chunk may take.
    limit: u64,
    /// The most that could be taken then, and the chunks of the drawing then.
    room: u64,
    chunks: u64,
}

#[cfg(test)]
thread_local! {
    static AT_LEAST: Cell<u64> = const { Cell::new(1) };
    /// The bytes of a chunk of SVG text and of SVGZ data.
    static SIZES: Cell<(u64, u64)> = const { Cell::new((TEXT, PACKED)) };
}

/// What `f` gives when a chunk is `text` bytes of SVG text or `packed` bytes of an SVGZ file.
#[cfg(test)]
pub(crate) fn with_chunks_of<T>(text: u64, packed: u64, f: impl FnOnce() -> T) -> T {
    struct Outer((u64, u64));
    impl Drop for Outer {
        fn drop(&mut self) {
            SIZES.set(self.0);
        }
    }
    let _outer = Outer(SIZES.replace((text, packed)));
    f()
}

/// The most bytes of SVG text and of an SVGZ file in one chunk.
fn sizes() -> (u64, u64) {
    #[cfg(test)]
    let sizes = SIZES.get();
    #[cfg(not(test))]
    let sizes = (TEXT, PACKED);
    sizes
}

/// What `f` gives when each SVG that this thread reads has at least `chunks` chunks.
#[cfg(test)]
pub(crate) fn with_at_least<T>(chunks: u64, f: impl FnOnce() -> T) -> T {
    struct Outer(u64);
    impl Drop for Outer {
        fn drop(&mut self) {
            AT_LEAST.set(self.0);
        }
    }
    let _outer = Outer(AT_LEAST.replace(chunks));
    f()
}

/// The chunks of an SVG with `bytes` of text that has `tags` start and end tags. The tags are no fewer than
/// the elements and the runs of text between them, which usvg counts as elements.
fn chunks_for(bytes: u64, tags: u64) -> Chunks {
    let of_text = Chunks::of(bytes, sizes().0).most(1);
    let of_tags = Chunks::of(tags, MAX_SVG_ELEMENTS as u64).most(1);
    let most = of_text.max(of_tags);
    #[cfg(test)]
    let most = most.max(AT_LEAST.get());
    Chunks::of(most, 1)
}

/// How long SVG text is: its bytes, and the start and end tags in them.
#[derive(Clone, Copy, Default)]
struct Length {
    bytes: u64,
    tags: u64,
}

impl Length {
    fn of(text: &[u8]) -> Self {
        Self { bytes: text.len() as u64, tags: text.iter().filter(|b| **b == b'<').count() as u64 }
    }

    fn and(self, other: Self) -> Self {
        Self { bytes: self.bytes.saturating_add(other.bytes), tags: self.tags.saturating_add(other.tags) }
    }

    fn chunks(self) -> Chunks {
        chunks_for(self.bytes, self.tags)
    }
}

/// The drawing being imported: what it is read from, and the chunks that gives.
#[derive(Clone, Copy)]
struct Drawing {
    /// Its text and the linked files that aren't SVGZ files.
    plain: Length,
    /// The text that the linked SVGZ files unpacked to.
    unpacked: Length,
    /// The bytes of the linked SVGZ files.
    packed: u64,
    chunks: Chunks,
    /// The chunks that its SVGZ data may unpack in. What SVGZ files unpacked to doesn't count, so that a small
    /// file which unpacks to a lot makes no room for another.
    unpacking: Chunks,
}

impl Drawing {
    fn of(plain: Length, unpacked: Length, packed: u64) -> Self {
        // The first chunk of the drawing has room for the first one of the SVGZ files.
        let more = Chunks::of(packed, sizes().1).most(1) - 1;
        let unpacking = Chunks::of(plain.chunks().most(1).saturating_add(more), 1);
        Self { plain, unpacked, packed, chunks: plain.and(unpacked).chunks(), unpacking }
    }
}

/// Counts linked file `id` (its path, with links resolved), which holds `bytes`, in the drawing being
/// imported. `None` when it is counted already or no drawing is imported. The text of an SVGZ file is counted
/// once it is unpacked ([`add_unpacked`]).
pub(crate) fn add_file(id: Arc<str>, bytes: &[u8]) -> Option<FileCredit> {
    let before = CURRENT.get()?;
    let Drawing { plain, unpacked, packed, .. } = before;
    if !FILES.with_borrow_mut(|files| files.insert(id.clone())) {
        return None;
    }
    let is_packed = crate::is_svgz(bytes);
    CURRENT.set(Some(if is_packed {
        Drawing::of(plain, unpacked, packed.saturating_add(bytes.len() as u64))
    } else {
        // An image has no tags, whatever its bytes are.
        let tags = if vectorcraft_doc::cmyk::image_format(bytes).is_some() { 0 } else { Length::of(bytes).tags };
        Drawing::of(plain.and(Length { bytes: bytes.len() as u64, tags }), unpacked, packed)
    }));
    Some(FileCredit { before: Some(before), id, is_packed })
}

/// The length that a linked file adds to the drawing being imported ([`add_file`]). Dropping the credit
/// restores the totals from before the file and lets only that file be counted again. Keep the credit
/// before counting another file.
pub(crate) struct FileCredit {
    before: Option<Drawing>,
    id: Arc<str>,
    /// Is it an SVGZ file?
    pub is_packed: bool,
}

impl FileCredit {
    /// Keeps the file's length in the totals.
    pub(crate) fn keep(mut self) {
        self.before = None;
    }

    /// Takes the file's length back and leaves it counted: it is the imported SVG, whose length counts already.
    pub(crate) fn mark_counted(mut self) {
        CURRENT.set(self.before.take());
    }
}

impl Drop for FileCredit {
    fn drop(&mut self) {
        if let Some(before) = self.before {
            CURRENT.set(Some(before));
            FILES.with_borrow_mut(|files| files.remove(&self.id));
        }
    }
}

/// Counts `text`, which a linked SVGZ file unpacked to, in the drawing being imported.
pub(crate) fn add_unpacked(text: &str) {
    if let Some(Drawing { plain, unpacked, packed, .. }) = CURRENT.get() {
        CURRENT.set(Some(Drawing::of(plain, unpacked.and(Length::of(text.as_bytes())), packed)));
    }
}

/// About the most bytes that the XML tree of `svg` takes for each tag, with what is measured of it.
const TAG_BYTES: u64 = 256;

/// About the most bytes that the XML tree of `svg` takes for each attribute.
const ATTRIBUTE_BYTES: u64 = 64;

/// Fails when SVG text `svg` is longer than one chunk and there isn't the memory for its XML tree. Where the free
/// memory isn't known, a long text with no more tags than one chunk may have is read.
pub(crate) fn need_tree(svg: &str) -> Result<(), SvgError> {
    let count = |of: u8| svg.bytes().filter(|b| *b == of).count() as u64;
    // Text this short is one chunk, whatever it holds.
    if svg.len() <= MAX_SVG_ELEMENTS {
        return Ok(());
    }
    let tags = count(b'<');
    let parts = [Chunks::of(svg.len() as u64, TEXT), Chunks::of(tags, MAX_SVG_ELEMENTS as u64)];
    if parts == [Chunks::default(); 2] || (parts[1] == Chunks::default() && free_memory().is_none()) {
        return Ok(());
    }
    need_memory(tags * TAG_BYTES + count(b'=') * ATTRIBUTE_BYTES).map_err(SvgError::from_source)
}

/// What `f` gives when the limits hold for each chunk of `svg`, the drawing it imports.
pub(crate) fn reading<T>(svg: &str, f: impl FnOnce() -> T) -> T {
    reading_file(svg, None, f)
}

/// [`reading`] of an SVG that comes from the file `id` ([`add_file`]), which adds nothing to it when it links
/// to itself.
pub(crate) fn reading_file<T>(svg: &str, id: Option<Arc<str>>, f: impl FnOnce() -> T) -> T {
    struct Outer(Option<Drawing>, HashSet<Arc<str>>, u64, Option<Short>);
    impl Drop for Outer {
        fn drop(&mut self) {
            CURRENT.set(self.0);
            FILES.set(std::mem::take(&mut self.1));
            ALLOWANCE.set(self.2);
            SHORT.set(self.3);
        }
    }
    let drawing = Drawing::of(Length::of(svg.as_bytes()), Length::default(), 0);
    let _outer = Outer(CURRENT.replace(Some(drawing)), FILES.replace(id.into_iter().collect()), ALLOWANCE.replace(0), SHORT.take());
    f()
}

/// Notes that something was left out of the drawing being imported, as it could take only `room` ([`writable`])
/// where one chunk may take `limit`.
pub(crate) fn note_short(limit: u64, room: u64) {
    if CURRENT.get().is_some() && SHORT.get().is_none() {
        SHORT.set(Some(Short { limit, room, chunks: current().most(1) }));
    }
}

/// What `import` gives for the drawing being imported. It runs once more when something was left out
/// ([`note_short`]) before linked files made room for it. Those files are counted by then and add nothing. The
/// first result stands when the second is an error, as a linked file can be gone by then.
pub(crate) fn with_room_of_files<T, E>(import: impl Fn() -> Result<T, E>) -> Result<T, E> {
    let first = import();
    let has_more_room = SHORT.take().is_some_and(|short| most(1) > short.chunks && writable(short.limit) > short.room);
    if has_more_room { import().or(first) } else { first }
}

/// The chunks of the drawing being imported.
fn current() -> Chunks {
    CURRENT.get().map_or_else(Chunks::default, |drawing| drawing.chunks)
}

/// The chunks that the SVGZ data of the drawing being imported may unpack in.
fn unpacking() -> Chunks {
    CURRENT.get().map_or_else(Chunks::default, |drawing| drawing.unpacking)
}

/// The most bytes that the SVGZ data of the drawing being imported may unpack to.
pub(crate) fn most_unpacked() -> u64 {
    unpacking().most(crate::MAX_SVGZ)
}

/// The most of something that the drawing being imported may take, of which one chunk may take `limit`.
pub(crate) fn most(limit: u64) -> u64 {
    current().most(limit)
}

/// [`most`] for a count.
pub(crate) fn count(limit: usize) -> usize {
    current().count(limit)
}

/// Why something doesn't fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Past {
    /// It is past the limit of all the chunks.
    Limit,
    /// It is past the limit of one chunk, and there isn't the memory for it.
    Memory,
}

/// The room for bytes kept in memory: one chunk's limit, and the limit of all the chunks while there is
/// free memory.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Room {
    most: u64,
    /// The bytes that may be taken without a look at the free memory.
    unasked: u64,
}

impl Room {
    /// The room in `chunks`, of which one may take `limit` bytes.
    pub(crate) fn of(chunks: Chunks, limit: u64) -> Self {
        Self { most: chunks.most(limit), unasked: limit }
    }

    /// The room in the drawing being imported, of whose chunks one may take `limit` bytes.
    pub(crate) fn here(limit: u64) -> Self {
        Self::of(current(), limit)
    }

    /// The room for what the SVGZ data of the drawing being imported unpacks to: [`crate::MAX_SVGZ`] for each
    /// chunk that it may unpack in.
    pub(crate) fn unpacked() -> Self {
        Self::of(unpacking(), crate::MAX_SVGZ)
    }

    /// The room left once `spent` bytes are taken.
    pub(crate) fn after(self, spent: u64) -> Self {
        let left = |bytes: u64| bytes.saturating_sub(spent);
        Self { most: left(self.most), unasked: left(self.unasked) }
    }

    /// The most bytes that may be taken.
    pub(crate) fn most(&self) -> u64 {
        self.most
    }

    /// Adds `bytes` to `buffer` if they fit. A buffer that has to grow does so once the memory for the larger
    /// one is known to be free.
    pub(crate) fn add(&self, buffer: &mut Vec<u8>, bytes: &[u8]) -> Result<(), Past> {
        let total = buffer.len().saturating_add(bytes.len());
        if total as u64 > self.most {
            return Err(Past::Limit);
        }
        if total > buffer.capacity() {
            // Half as long again, but no longer than may be taken without asking while `total` isn't.
            let most = if total as u64 <= self.unasked { self.unasked } else { self.most };
            let longer_by = |spare: usize| total.saturating_add(spare).min(usize::try_from(most).unwrap_or(usize::MAX));
            let larger = longer_by(total / 2);
            let larger = if larger as u64 <= self.unasked {
                larger
            } else {
                let free = free_memory().ok_or(Past::Memory)?;
                [larger, longer_by((total / 2).min(STEP as usize)), total]
                    .into_iter()
                    .find(|&size| free >= (size as u64).saturating_add(SPARE_MEMORY))
                    .ok_or(Past::Memory)?
            };
            // The free memory can be gone by now, and within one chunk's limit it isn't asked for.
            buffer.try_reserve_exact(larger - buffer.len()).map_err(|_| Past::Memory)?;
        }
        buffer.extend_from_slice(bytes);
        Ok(())
    }
}

/// Whether `total` bytes fit in the drawing being imported, of whose chunks one may take `limit`, when the
/// last `more` of them aren't in memory yet.
pub(crate) fn fits(total: u64, limit: u64, more: u64) -> Result<(), Past> {
    if total > most(limit) {
        return Err(Past::Limit);
    }
    if total <= limit {
        return Ok(());
    }
    let charge = more.max(1);
    if let Some(left) = ALLOWANCE.get().checked_sub(charge) {
        ALLOWANCE.set(left);
    } else {
        need_memory(more.saturating_add(STEP)).map_err(|_| Past::Memory)?;
        if CURRENT.get().is_some() {
            ALLOWANCE.set(STEP);
        }
    }
    Ok(())
}

/// The most bytes that may be written while the drawing is imported, of which one chunk may take `limit`:
/// [`most`], or what the free memory has room for where that is less and more than `limit`.
pub(crate) fn writable(limit: u64) -> u64 {
    writable_in(current(), limit, 0)
}

/// More bytes that can be written after `spent` bytes are already in memory.
pub(crate) fn writable_after(limit: u64, spent: u64) -> (u64, Past) {
    let chunks = current();
    let left = writable_in(chunks, limit, spent);
    let past = if left < chunks.most(limit).saturating_sub(spent) { Past::Memory } else { Past::Limit };
    (left, past)
}

/// [`most`] and [`writable`] for SVG text `svg`: in the drawing being imported, or in `svg` itself outside an
/// import.
pub(crate) fn written_for(svg: &str, limit: u64) -> (u64, u64) {
    let chunks = CURRENT.get().map_or_else(|| Length::of(svg.as_bytes()).chunks(), |drawing| drawing.chunks);
    (chunks.most(limit), writable_in(chunks, limit, 0))
}

/// More bytes that fit in `chunks` after `spent` bytes.
fn writable_in(chunks: Chunks, limit: u64, spent: u64) -> u64 {
    let most = chunks.most(limit).saturating_sub(spent);
    let unasked = limit.saturating_sub(spent);
    if most == unasked { unasked } else { free_memory().map_or(0, |free| free.saturating_sub(SPARE_MEMORY)).clamp(unasked, most) }
}

/// Whether the free memory leaves less than [`most`] to write ([`writable`]).
pub(crate) fn is_short(limit: u64) -> bool {
    writable(limit) < most(limit)
}

/// Fails when a drawing of several chunks that takes about `bytes` of memory is `past` what one chunk may
/// take and there isn't that much memory.
pub(crate) fn need(past: bool, bytes: u64) -> Result<(), SvgError> {
    if past && current() != Chunks::default() { need_memory(bytes).map_err(SvgError::from_source) } else { Ok(()) }
}

impl SvgError {
    /// The error of an SVG whose bytes can't be read any further.
    pub(crate) fn from_source(e: SourceError) -> Self {
        match e {
            SourceError::Memory => Self::NoMemory,
            e => Self::Parse(e.to_string()),
        }
    }
}

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests {
    use vectorcraft_doc::source::with_free;

    use super::*;

    #[test]
    fn a_drawing_has_a_chunk_for_each_part_of_its_text_or_its_elements() {
        let chunks = |bytes, tags| chunks_for(bytes, tags).most(1);
        assert_eq!([chunks(0, 0), chunks(TEXT, MAX_SVG_ELEMENTS as u64)], [1, 1]);
        assert_eq!([chunks(TEXT + 1, 0), chunks(0, MAX_SVG_ELEMENTS as u64 + 1)], [2, 2]);
        assert_eq!(chunks(3 * TEXT, 5 * MAX_SVG_ELEMENTS as u64), 5, "the larger number of chunks counts");
    }

    #[test]
    fn a_limit_scales_only_while_a_drawing_is_read() {
        assert_eq!((most(10), count(10)), (10, 10));
        with_at_least(3, || {
            reading("<svg/>", || {
                assert_eq!((most(10), count(10)), (30, 30));
                with_at_least(1, || reading("<svg/>", || assert_eq!(most(10), 10, "a drawing read inside it has its own")));
                assert_eq!(most(10), 30);
            });
        });
        assert_eq!(most(10), 10);
    }

    /// `f` for a drawing of 6 bytes from the file `own.svg`, where a chunk is 10 bytes of text or of an SVGZ file.
    fn in_small_chunks(f: impl FnOnce()) {
        with_chunks_of(10, 10, || reading_file("<svg/>", Some("own.svg".into()), f));
    }

    fn count_file(id: &str, bytes: &[u8]) -> bool {
        let Some(credit) = add_file(id.into(), bytes) else { return false };
        let is_packed = credit.is_packed;
        credit.keep();
        is_packed
    }

    #[test]
    fn a_linked_file_adds_its_length_once() {
        in_small_chunks(|| {
            assert_eq!(most(1), 1);
            assert!(!count_file("own.svg", &[b' '; 100]));
            assert_eq!(most(1), 1, "a drawing that links to itself");
            assert!(!count_file("a.svg", &[b' '; 4]));
            assert_eq!(most(1), 1);
            assert!(!count_file("b.svg", &[b' '; 10]));
            assert_eq!((most(1), most_unpacked()), (2, 2 * crate::MAX_SVGZ));
            assert!(!count_file("b.svg", &[b' '; 10]));
            assert_eq!(most(1), 2, "a file read again");
            reading("<svg/>", || assert_eq!(most(1), 1, "a drawing read inside it has its own files"));
            assert!(!count_file("b.svg", &[b' '; 10]));
            assert_eq!(most(1), 2);
        });
        assert!(!count_file("a.svg", &[0x1f, 0x8b]), "no drawing is imported");
    }

    /// The second run counts only when it gives something, and only linked files that make room bring it.
    #[test]
    fn a_failed_second_run_keeps_the_first_result() {
        let run = |linked: usize, second: Result<u8, u8>| {
            let runs = Cell::new(0);
            let result = with_free(Some(u64::MAX), None, || {
                with_chunks_of(10, 10, || {
                    reading("<svg/>", || {
                        with_room_of_files(|| {
                            note_short(1, 1);
                            count_file("a.svg", &vec![b' '; linked]);
                            runs.set(runs.get() + 1);
                            if runs.get() == 1 { Ok(1) } else { second }
                        })
                    })
                })
            });
            (result, runs.get())
        };
        assert_eq!([run(10, Ok(2)), run(10, Err(0)), run(1, Ok(2))], [(Ok(2), 2), (Ok(1), 2), (Ok(1), 1)]);
    }

    #[test]
    fn a_linked_image_adds_its_bytes_and_no_tags() {
        let image = [b"\x89PNG\r\n\x1a\n".as_slice(), &vec![b'<'; MAX_SVG_ELEMENTS]].concat();
        let added = |bytes: &[u8]| {
            reading("<svg/>", || {
                assert!(!count_file("a", bytes));
                most(1)
            })
        };
        assert_eq!((added(&image), added(&image[8..])), (1, 2));
        assert_eq!(with_chunks_of(image.len() as u64, 10, || added(&image)), 2);
    }

    #[test]
    fn a_linked_svgz_file_adds_room_to_unpack_by_its_own_bytes() {
        let packed = |length: usize| {
            let mut bytes = vec![0; length];
            bytes[..4].copy_from_slice(&[0x1f, 0x8b, 8, 0]);
            bytes
        };
        in_small_chunks(|| {
            assert!(count_file("a.svgz", &packed(10)));
            assert_eq!((most(1), most_unpacked()), (1, crate::MAX_SVGZ));
            add_unpacked(&" ".repeat(94));
            assert_eq!((most(1), most_unpacked()), (10, crate::MAX_SVGZ), "what it unpacked to makes no room to unpack more");
            assert!(count_file("b.svgz", &packed(4)));
            assert_eq!((most(1), most_unpacked()), (10, 2 * crate::MAX_SVGZ));
            assert!(!count_file("b.svgz", &packed(4)), "its text is counted already");
        });
    }

    #[test]
    fn past_one_chunk_the_memory_has_to_be_free() {
        let take = |free: Option<u64>, total: u64| with_at_least(3, || reading("<svg/>", || with_free(free, None, || fits(total, 100, 50))));
        assert_eq!(take(Some(0), 100), Ok(()), "one chunk's limit needs no look at the memory");
        let room = SPARE_MEMORY + STEP + 50;
        assert_eq!(take(Some(room), 101), Ok(()));
        assert_eq!(take(Some(room), 300), Ok(()));
        assert_eq!(take(Some(room), 301), Err(Past::Limit));
        assert_eq!(take(Some(room - 1), 101), Err(Past::Memory));
        assert_eq!(take(None, 101), Err(Past::Memory), "memory that isn't known");
        assert_eq!(Room::of(Chunks::of(3, 1), 100).after(150).most(), 150);
    }

    #[test]
    fn a_read_checks_free_memory_again_after_spending_its_allowance() {
        with_at_least(2, || {
            reading("<svg/>", || {
                let limit = 2 * STEP;
                with_free(Some(SPARE_MEMORY + STEP + 1), None, || assert_eq!(fits(limit + 1, limit, 1), Ok(())));
                with_free(Some(0), None, || {
                    reading("<svg/>", || assert_eq!(fits(101, 100, 1), Err(Past::Memory)));
                    assert_eq!(fits(limit + 1 + STEP, limit, STEP), Ok(()));
                    assert_eq!(fits(limit + 2 + STEP, limit, 1), Err(Past::Memory));
                });
            });
        });
    }

    #[test]
    fn a_buffer_grows_once_the_memory_for_it_is_free() {
        // The length and capacity of a buffer of 80 bytes once `bytes` more are added.
        let add = |free: u64, bytes: usize| {
            let mut buffer = vec![0; 80];
            with_free(Some(free), None, || Room::of(Chunks::of(3, 1), 100).add(&mut buffer, &vec![0; bytes]))
                .map(|()| (buffer.len(), buffer.capacity() >= 150))
                .map_err(|past| (past, buffer.len()))
        };
        assert_eq!(add(0, 20), Ok((100, false)), "one chunk's limit needs no look at the memory");
        // 101 bytes go in a buffer of 151.
        assert_eq!(add(SPARE_MEMORY + 151, 21), Ok((101, true)));
        assert_eq!(add(SPARE_MEMORY + 150, 21), Ok((101, false)));
        assert_eq!(add(SPARE_MEMORY + 101, 21), Ok((101, false)));
        assert_eq!(add(SPARE_MEMORY + 100, 21), Err((Past::Memory, 80)));
        assert_eq!(add(u64::MAX, 220), Ok((300, true)));
        assert_eq!(add(u64::MAX, 221), Err((Past::Limit, 80)));
        // Where half as long again doesn't fit, a long buffer grows by one step.
        let long = 3 * STEP;
        let grows = |free: u64| {
            let mut buffer = vec![0; long as usize];
            with_free(Some(SPARE_MEMORY + free), None, || Room::of(Chunks::of(3, 1), long).add(&mut buffer, &[0])).map(|()| buffer.capacity() as u64)
        };
        assert_eq!(grows(long + 1 + STEP), Ok(long + 1 + STEP));
        assert_eq!(grows(long + STEP), Ok(long + 1));
        assert_eq!(grows(long), Err(Past::Memory));
    }

    #[test]
    fn the_tree_of_a_longer_drawing_needs_its_memory() {
        let needs = |free: u64, svg: &str| with_free(Some(SPARE_MEMORY + free), None, || need_tree(svg).is_ok());
        let one = "<".repeat(MAX_SVG_ELEMENTS);
        assert!(needs(0, &one), "one chunk");
        let two = format!("{one}<=");
        let tree = (MAX_SVG_ELEMENTS as u64 + 1) * TAG_BYTES + ATTRIBUTE_BYTES;
        assert_eq!((needs(tree, &two), needs(tree - 1, &two)), (true, false));
        // Longer than a chunk of text, with few tags.
        let text = " ".repeat(TEXT as usize) + "<";
        assert_eq!((needs(TAG_BYTES, &text), needs(TAG_BYTES - 1, &text)), (true, false));
        // Where the free memory isn't known, only a text with more tags than a chunk may have is refused.
        assert_eq!((need_tree(&text).is_ok(), need_tree(&two).is_ok()), (true, false));
    }

    #[test]
    fn what_is_written_stays_within_the_free_memory_past_one_chunk() {
        let written = |chunks, free| {
            with_at_least(chunks, || reading("<svg/>", || with_free(Some(SPARE_MEMORY + free), None, || (writable(100), is_short(100)))))
        };
        assert_eq!(written(1, 0), (100, false));
        assert_eq!([0, 250, 300, 1000].map(|free| written(3, free)), [(100, true), (250, true), (300, false), (300, false)]);
    }

    #[test]
    fn a_drawing_of_one_chunk_needs_no_look_at_the_memory() {
        let needs = |chunks, past| with_at_least(chunks, || reading("<svg/>", || with_free(Some(0), None, || need(past, 1))));
        assert!(needs(1, true).is_ok() && needs(2, false).is_ok());
        let err = needs(2, true).unwrap_err();
        assert!(matches!(err, SvgError::NoMemory), "{err:?}");
        assert_eq!(err.to_string(), SourceError::Memory.to_string());
    }
}
