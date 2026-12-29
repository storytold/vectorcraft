//! The chunks an SVG is read in, which scale the import's limits.
//!
//! The limits on what a whole drawing may expand to (elements, objects, copied styles, selector tests,
//! linked and embedded files) hold for each chunk of its text, so a longer drawing may expand to more, and
//! a short one that expands to more than its length explains is still refused. A chunk is [`TEXT`] bytes of
//! text, or as many elements as one chunk may expand to, whichever gives more chunks: a drawing is never
//! refused for the number of elements written in it. What goes past one chunk's limit on something kept in
//! memory also needs that memory to be free. In the web app a drawing is one chunk.
//!
//! The SVG images and linked files of a drawing are read in its chunks, not in chunks of their own.

use std::cell::Cell;

use craft_svg::guard::{MAX_ENTITY_EXPANSION, entities_expand_past};
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, SourceError, free_memory, need_memory};

use crate::import::MAX_SVG_ELEMENTS;
use crate::{SvgError, entities};

/// The most bytes of SVG text in one chunk.
const TEXT: u64 = 64 << 20;

/// The most bytes of an SVGZ file in one chunk, which may unpack to [`crate::MAX_SVGZ`].
pub(crate) const PACKED: u64 = 4 << 20;

/// The bytes a buffer may grow by between two looks at the free memory.
const STEP: u64 = 4 << 20;

thread_local! {
    /// The chunks of the drawing that this thread imports; `None` while it imports none.
    static CURRENT: Cell<Option<Chunks>> = const { Cell::new(None) };
    /// The remaining bytes from the last free memory check.
    static ALLOWANCE: Cell<u64> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    static AT_LEAST: Cell<u64> = const { Cell::new(1) };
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
    let of_text = Chunks::of(bytes, TEXT).most(1);
    let of_tags = Chunks::of(tags, MAX_SVG_ELEMENTS as u64).most(1);
    let most = of_text.max(of_tags);
    #[cfg(test)]
    let most = most.max(AT_LEAST.get());
    Chunks::of(most, 1)
}

/// The chunks of SVG text `svg`.
fn of(svg: &str) -> Chunks {
    chunks_for(svg.len() as u64, svg.bytes().filter(|b| *b == b'<').count() as u64)
}

/// About the most bytes that an XML tree takes for each tag written in the SVG, with what is measured of it: the
/// element and the text after it, in a list that grows once.
const TAG_BYTES: u64 = 256;

/// The bytes that an XML tree takes for each attribute written in the SVG: the reader makes room for all of them
/// before it reads the first.
const ATTRIBUTE_BYTES: u64 = 72;

/// How much more a tag and an attribute take where entities hold tags: the lists of the tree are longer than the
/// reader made room for, so each is copied to one twice as long.
const TAG_GROWTH: u64 = 2;
const ATTRIBUTE_GROWTH: u64 = 3;

/// About the most bytes that a reference to an entity takes in the list of the parts of a text.
const REFERENCE_BYTES: u64 = 128;

/// How many copies of an entity's text there are at once: its parts, a buffer that grows and the text kept.
const EXPANDED_COPIES: u64 = 4;

/// The bytes that a text of its own takes in the XML tree besides its characters.
const COPY_BYTES: u64 = 32;

/// How many times the bytes written for an SVG are in memory at once: in edits that grow as they are written, and
/// in the text they are put in.
pub(crate) const WRITTEN_COPIES: u64 = 4;

/// Whether `text` has one of `bytes`.
fn has(text: &str, bytes: &[u8]) -> bool {
    text.bytes().any(|b| bytes.contains(&b))
}

/// The texts and attribute values that the XML reader copies.
#[derive(Default)]
struct Copies {
    /// The bytes of them all.
    all: u64,
    /// The bytes of the longest one.
    longest: u64,
    /// The bytes and the parts (texts and CDATA sections) of the text the scan is in, and whether the reader changes one.
    text: (u64, u32, bool),
}

impl Copies {
    fn add(&mut self, bytes: u64, copies: u64) {
        self.all = self.all.saturating_add(bytes.saturating_mul(copies)).saturating_add(COPY_BYTES);
        self.longest = self.longest.max(bytes);
    }

    /// One more part of the text the scan is in, in which the reader changes the bytes `changed`.
    fn part(&mut self, part: &str, changed: &[u8]) {
        if !part.is_empty() {
            let (bytes, parts, is_changed) = self.text;
            self.text = (bytes + part.len() as u64, parts.saturating_add(1), is_changed || has(part, changed));
        }
    }

    /// The text the scan is in ends. One of several parts is made of copies of them.
    fn end_text(&mut self) {
        let (bytes, parts, is_changed) = std::mem::take(&mut self.text);
        if parts > 1 {
            self.add(bytes, 2);
        } else if is_changed {
            self.add(bytes, 1);
        }
    }

    /// The values in the tag that `tag` starts with. What is left of it follows the tag.
    fn tag<'a>(&mut self, tag: &'a str) -> &'a str {
        let mut rest = tag;
        while let Some(at) = rest.find(['"', '\'', '>']) {
            let (mark, after) = rest[at..].split_at(1);
            if mark == ">" {
                return after;
            }
            let (value, after) = after.split_once(mark).unwrap_or((after, ""));
            if has(value, b"&\r\n\t") {
                self.add(value.len() as u64, 1);
            }
            rest = after;
        }
        ""
    }
}

/// About the bytes of the texts and attribute values of `svg` that the XML reader copies: those with a reference or
/// a line end it changes, and texts beside a CDATA section. The longest one is also in a buffer that grows to twice
/// its length.
fn copied(svg: &str) -> u64 {
    // How many bytes of `text` are before its first `<`.
    let to_markup = |text: &str| text.find('<').unwrap_or(text.len());
    let mut copies = Copies::default();
    let mut rest = &svg[to_markup(svg)..];
    while !rest.is_empty() {
        let after = if let Some(body) = rest.strip_prefix("<![CDATA[") {
            let (section, after) = body.split_once("]]>").unwrap_or((body, ""));
            copies.part(section, b"\r");
            after
        } else {
            copies.end_text();
            if let Some(len) = entities::markup_len(rest) {
                &rest[len..]
            } else {
                let end = 1 + to_markup(&rest[1..]);
                let text = copies.tag(&rest[1..end]);
                &rest[end - text.len()..]
            }
        };
        let (text, next) = after.split_at(to_markup(after));
        copies.part(text, b"&\r");
        rest = next;
    }
    copies.end_text();
    copies.all.saturating_add(copies.longest.saturating_mul(2))
}

/// About the most bytes that the XML tree of `svg` takes, which has `tags` tags as it is written, while it is read.
fn tree_bytes(svg: &str, tags: u64) -> u64 {
    let added = entities::added(svg);
    let attributes = (svg.bytes().filter(|b| *b == b'=').count() as u64).saturating_add(added.attributes);
    let (tag, attribute) = if added.tags == 0 { (TAG_BYTES, ATTRIBUTE_BYTES) } else { (TAG_GROWTH * TAG_BYTES, ATTRIBUTE_GROWTH * ATTRIBUTE_BYTES) };
    [
        tags.saturating_add(added.tags).saturating_mul(tag),
        attributes.saturating_mul(attribute),
        added.references.saturating_mul(REFERENCE_BYTES),
        added.bytes.saturating_mul(EXPANDED_COPIES),
        copied(svg),
    ]
    .into_iter()
    .fold(0, u64::saturating_add)
}

/// Fails when SVG text `svg` is longer than one chunk, or its entities expand to more than those of one chunk may,
/// and there isn't the memory for its XML tree. Where the free memory isn't known, a long text with no more tags than
/// one chunk may have is read.
pub(crate) fn need_tree(svg: &str) -> Result<(), SvgError> {
    let tags = svg.bytes().filter(|b| *b == b'<').count() as u64;
    let parts = [Chunks::of(svg.len() as u64, TEXT), Chunks::of(tags, MAX_SVG_ELEMENTS as u64)];
    let is_one = parts == [Chunks::default(); 2] && !entities_expand_past(svg, MAX_ENTITY_EXPANSION);
    if is_one || (parts[1] == Chunks::default() && free_memory().is_none()) {
        return Ok(());
    }
    need_memory(tree_bytes(svg, tags)).map_err(SvgError::from_source)
}

/// What `f` gives when the limits hold for each chunk of `svg`, the drawing it imports.
pub(crate) fn reading<T>(svg: &str, f: impl FnOnce() -> T) -> T {
    struct Outer(Option<Chunks>, u64);
    impl Drop for Outer {
        fn drop(&mut self) {
            CURRENT.set(self.0);
            ALLOWANCE.set(self.1);
        }
    }
    let _outer = Outer(CURRENT.replace(Some(of(svg))), ALLOWANCE.replace(0));
    f()
}

/// The chunks of the drawing being imported.
fn current() -> Chunks {
    CURRENT.get().unwrap_or_default()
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
    if has_memory(total, limit, more) { Ok(()) } else { Err(Past::Memory) }
}

/// Whether there is the memory for the last `more` of `total` bytes, which only bytes past one chunk's `limit` in
/// a drawing of several chunks need. Unlike [`fits`], it is for what is kept past the limit of all the chunks too.
pub(crate) fn has_memory(total: u64, limit: u64, more: u64) -> bool {
    if total <= limit || current() == Chunks::default() {
        return true;
    }
    if let Some(left) = ALLOWANCE.get().checked_sub(more.max(1)) {
        ALLOWANCE.set(left);
        return true;
    }
    let is_free = need_memory(more.saturating_add(STEP)).is_ok();
    if is_free {
        ALLOWANCE.set(STEP);
    }
    is_free
}

/// The most bytes of memory that something in the drawing being imported may take, of which one chunk may take
/// `limit`: [`most`], or the free memory where that is less and more than `limit`.
pub(crate) fn available(limit: u64) -> u64 {
    room_in(current(), limit, 0, 1)
}

/// The most bytes that may be written while the drawing is imported, of which one chunk may take `limit`:
/// [`most`], or what the free memory has room for, [`WRITTEN_COPIES`] times, where that is less and more than
/// `limit`.
pub(crate) fn writable(limit: u64) -> u64 {
    room_in(current(), limit, 0, WRITTEN_COPIES)
}

/// More bytes that can be written ([`writable`]) after `spent` bytes are already in memory.
pub(crate) fn writable_after(limit: u64, spent: u64) -> (u64, Past) {
    let chunks = current();
    let left = room_in(chunks, limit, spent, WRITTEN_COPIES);
    let past = if left < chunks.most(limit).saturating_sub(spent) { Past::Memory } else { Past::Limit };
    (left, past)
}

/// [`most`] and [`available`] for SVG text `svg`: in the drawing being imported, or in `svg` itself outside an
/// import.
pub(crate) fn available_for(svg: &str, limit: u64) -> (u64, u64) {
    let chunks = CURRENT.get().unwrap_or_else(|| of(svg));
    (chunks.most(limit), room_in(chunks, limit, 0, 1))
}

/// More bytes that fit in `chunks` after `spent` bytes, when `copies` of them are in memory at once.
fn room_in(chunks: Chunks, limit: u64, spent: u64, copies: u64) -> u64 {
    let most = chunks.most(limit).saturating_sub(spent);
    let unasked = limit.saturating_sub(spent);
    if most == unasked {
        return unasked;
    }
    (free_memory().map_or(0, |free| free.saturating_sub(SPARE_MEMORY)) / copies).clamp(unasked, most)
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
        // What is kept past the limit of all the chunks needs its memory too.
        let kept = |chunks, free: u64, total: u64| {
            with_at_least(chunks, || reading("<svg/>", || with_free(Some(free), None, || has_memory(total, 100, 50))))
        };
        assert_eq!([kept(3, room, 301), kept(3, room - 1, 301), kept(3, 0, 100), kept(1, 0, 301)], [true, false, true, true]);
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
        // A namespace in an entity, as drawing apps write it, adds next to nothing to a long drawing.
        let named = r#"<!DOCTYPE svg [<!ENTITY n "http://www.w3.org/2000/svg">]><svg xmlns="&n;">"#.to_string() + &text;
        assert_eq!((needs(2000, &named), needs(500, &named)), (true, false));
    }

    #[test]
    fn the_tags_in_entities_need_memory_for_the_tree_past_one_chunk() {
        let needs = |free: u64, svg: &str| with_free(Some(SPARE_MEMORY + free), None, || need_tree(svg).is_ok());
        // More than one MiB of elements, shown `times`.
        let count = 1 << 17;
        let shown = |times: usize| format!("<!DOCTYPE svg [<!ENTITY g \"{}\">]><svg>{}</svg>", "<g a=''/>".repeat(count), "&g;".repeat(times));
        assert!(needs(0, &shown(8)), "what one chunk may expand to needs no look at the memory");
        let elements = 16 * count as u64 * (TAG_GROWTH * TAG_BYTES + ATTRIBUTE_GROWTH * ATTRIBUTE_BYTES);
        assert_eq!((needs(elements, &shown(16)), needs(2 * elements, &shown(16))), (false, true));
    }

    #[test]
    fn the_texts_that_the_reader_changes_are_counted_as_copies() {
        assert_eq!(copied("<a b=\"x\">text\n<c/></a>\n"), 0, "all of it is lent");
        assert_eq!(copied("<a\r\n\tb=\"x\"\n\tc='y'/>"), 0, "line ends between attributes change no value");
        // One copy, and a buffer that grows to twice its length.
        let one = |text: &str| 3 * text.len() as u64 + COPY_BYTES;
        assert_eq!(copied("<a b=\"x&amp;y\" c=\"z\"/>text<c/>"), one("x&amp;y"));
        assert_eq!(copied("<a b=\"1>2\" c='x\ny'/>text<c/>"), one("x\ny"));
        assert_eq!(copied("<a>x&amp;y>z<c/></a>"), one("x&amp;y>z"));
        assert_eq!(copied("<a>\r<b c=\"\r\r\"/>"), (1 + 2) + 2 * COPY_BYTES + 2 * 2);
        // A CDATA section counts whole, and with the text beside it twice: its parts are joined.
        assert_eq!(copied("<a><![CDATA[x<y]]></a>"), 0);
        assert_eq!(copied("<a><![CDATA[x<y\r]]></a>"), one("x<y\r"));
        assert_eq!(copied("<a>x<![CDATA[<y]]></a>"), one("x<y") + "x<y".len() as u64);
        // What is in comments, declarations and processing instructions is lent.
        assert_eq!(copied("<!DOCTYPE a [<!ENTITY b \"<c/>\r\">]><?d '\r'?><a><!-- '\r<b> --></a>"), 0);
    }

    #[test]
    fn what_is_written_stays_within_the_free_memory_past_one_chunk() {
        let within =
            |chunks, free, f: fn() -> (u64, bool)| with_at_least(chunks, || reading("<svg/>", || with_free(Some(SPARE_MEMORY + free), None, f)));
        let written = |chunks, free| within(chunks, WRITTEN_COPIES * free, || (writable(100), is_short(100)));
        assert_eq!(written(1, 0), (100, false));
        assert_eq!([0, 250, 300, 1000].map(|free| written(3, free)), [(100, true), (250, true), (300, false), (300, false)]);
        // Memory that is counted whole.
        let kept = |chunks, free| within(chunks, free, || (available(100), false)).0;
        assert_eq!((kept(1, 0), [0, 250, 300, 1000].map(|free| kept(3, free))), (100, [100, 250, 300, 300]));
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
