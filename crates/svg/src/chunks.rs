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
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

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
    /// The drawing that this thread imports; `None` while it imports none.
    static CURRENT: Cell<Option<Drawing>> = const { Cell::new(None) };
    /// The files counted in it ([`add_file`]), its own with them, and what each adds that can be taken back.
    static FILES: RefCell<HashMap<Arc<str>, Option<Added>>> = RefCell::default();
    /// The remaining bytes from the last free memory check.
    static ALLOWANCE: Cell<u64> = const { Cell::new(0) };
    /// What the drawing was short of, each limit once ([`note_short`]).
    static SHORT: RefCell<Vec<Short>> = const { RefCell::new(vec![]) };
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

    fn less(self, other: Self) -> Self {
        Self { bytes: self.bytes.saturating_sub(other.bytes), tags: self.tags.saturating_sub(other.tags) }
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

    /// What it has more than `before`.
    fn less(self, before: Self) -> Added {
        (self.plain.less(before.plain), self.unpacked.less(before.unpacked), self.packed.saturating_sub(before.packed))
    }
}

/// What a linked file adds: its plain text, the text it unpacked to and the bytes of an SVGZ file.
type Added = (Length, Length, u64);

/// What is counted in the drawing being imported, and what that was short of, at one time.
pub(crate) struct Counted {
    drawing: Option<Drawing>,
    files: HashMap<Arc<str>, Option<Added>>,
    short: Vec<Short>,
}

/// What is counted in the drawing being imported now.
pub(crate) fn counted() -> Counted {
    Counted { drawing: CURRENT.get(), files: FILES.with_borrow(HashMap::clone), short: SHORT.with_borrow(Vec::clone) }
}

impl Counted {
    /// Goes back to it, in the same drawing.
    pub(crate) fn restore(&self) {
        CURRENT.set(self.drawing);
        FILES.set(self.files.clone());
        SHORT.set(self.short.clone());
    }
}

/// Counts linked file `id` (its path, with links resolved), which holds `bytes`, in the drawing being
/// imported. `None` when it is counted already or no drawing is imported. The text of an SVGZ file is counted
/// once it is unpacked ([`add_unpacked`]).
pub(crate) fn add_file(id: Arc<str>, bytes: &[u8]) -> Option<FileCredit> {
    let before = CURRENT.get()?;
    let Drawing { plain, unpacked, packed, .. } = before;
    if !insert_file(id.clone(), None) {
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

/// Notes that file `id` is counted, with what it adds. `false` when it is counted already.
fn insert_file(id: Arc<str>, added: Option<Added>) -> bool {
    FILES.with_borrow_mut(|files| match files.entry(id) {
        Entry::Vacant(entry) => {
            entry.insert(added);
            true
        }
        Entry::Occupied(_) => false,
    })
}

/// The length of file `id`, which is counted and can be taken back ([`FileCredit::keep_for_now`]).
pub(crate) fn length_of(id: &Arc<str>) -> Option<FileLength> {
    let added = FILES.with_borrow(|files| files.get(id).copied()).flatten()?;
    Some(FileLength { id: id.clone(), added })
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

    /// [`FileCredit::keep`], giving the length, for a file of which something has yet to be shown.
    pub(crate) fn keep_for_now(self) -> FileLength {
        let length = self.length();
        self.keep();
        FILES.with_borrow_mut(|files| files.insert(length.id.clone(), Some(length.added)));
        length
    }

    /// The length that the file adds, by which it can be taken back once the credit is kept.
    pub(crate) fn length(&self) -> FileLength {
        let added = self.before.zip(CURRENT.get()).map(|(before, with)| with.less(before)).unwrap_or_default();
        FileLength { id: self.id.clone(), added }
    }
}

/// The length of a linked file in the drawing being imported, which can be taken back and counted again.
pub(crate) struct FileLength {
    id: Arc<str>,
    added: Added,
}

impl FileLength {
    /// The id of the file ([`add_file`]).
    pub(crate) fn id(&self) -> &Arc<str> {
        &self.id
    }

    /// Counts the file, unless it is counted already.
    pub(crate) fn count(&self) {
        let (plain, unpacked, packed) = self.added;
        if let Some(drawing) = CURRENT.get()
            && insert_file(self.id.clone(), Some(self.added))
        {
            CURRENT.set(Some(Drawing::of(drawing.plain.and(plain), drawing.unpacked.and(unpacked), drawing.packed.saturating_add(packed))));
        }
    }

    /// Takes the file's length back, if it is counted.
    pub(crate) fn take_back(&self) {
        let (plain, unpacked, packed) = self.added;
        if let Some(drawing) = CURRENT.get()
            && FILES.with_borrow_mut(|files| files.remove(&self.id)).is_some()
        {
            CURRENT.set(Some(Drawing::of(drawing.plain.less(plain), drawing.unpacked.less(unpacked), drawing.packed.saturating_sub(packed))));
        }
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
    reading_file(svg, None, f)
}

/// [`reading`] of an SVG that comes from the file `id` ([`add_file`]), which adds nothing to it when it links
/// to itself.
pub(crate) fn reading_file<T>(svg: &str, id: Option<Arc<str>>, f: impl FnOnce() -> T) -> T {
    struct Outer(Counted, u64);
    impl Drop for Outer {
        fn drop(&mut self) {
            self.0.restore();
            ALLOWANCE.set(self.1);
        }
    }
    let drawing = Drawing::of(Length::of(svg.as_bytes()), Length::default(), 0);
    let files = id.into_iter().map(|id| (id, None)).collect();
    let outer = Counted { drawing: CURRENT.replace(Some(drawing)), files: FILES.replace(files), short: SHORT.take() };
    let _outer = Outer(outer, ALLOWANCE.replace(0));
    f()
}

/// Notes that something was left out of the drawing being imported, as it could take only `room` ([`writable`])
/// where one chunk may take `limit`.
pub(crate) fn note_short(limit: u64, room: u64) {
    if CURRENT.get().is_some() {
        SHORT.with_borrow_mut(|all| {
            if all.iter().all(|short| short.limit != limit) {
                all.push(Short { limit, room, chunks: current().most(1) });
            }
        });
    }
}

/// What `attempt` gives for the drawing being imported. It runs once more when something was left out
/// ([`note_short`]) before linked files made room for it. Those files are counted by then and add nothing. The
/// first result stands when the second is an error or `has_lost` something the first one has, as a linked file
/// can be gone by then.
pub(crate) fn with_room_of_files<T, E>(attempt: impl Fn() -> Result<T, E>, has_lost: impl Fn(&T, &T) -> bool) -> Result<T, E> {
    let first = attempt();
    let has_more_room = SHORT.take().iter().any(|short| most(1) > short.chunks && writable(short.limit) > short.room);
    if !has_more_room {
        return first;
    }
    match (first, attempt()) {
        (Ok(first), Ok(second)) if has_lost(&first, &second) => Ok(first),
        (first, second) => second.or(first),
    }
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
    let chunks = CURRENT.get().map_or_else(|| Length::of(svg.as_bytes()).chunks(), |drawing| drawing.chunks);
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

    /// A file whose length is taken back adds nothing until it is counted, and then all it added before, once.
    #[test]
    fn a_file_taken_back_counts_once_something_of_it_is_shown() {
        let packed = [0x1f, 0x8b, 8, 0];
        let cases = [([b' '; 10].as_slice(), 0, (2, 2 * crate::MAX_SVGZ), 2), (&packed, 94, (10, crate::MAX_SVGZ), 11)];
        for (bytes, unpacked, with, with_both) in cases {
            in_small_chunks(|| {
                let credit = add_file("a.svg".into(), bytes).unwrap();
                add_unpacked(&" ".repeat(unpacked));
                let length = credit.keep_for_now();
                assert_eq!((most(1), most_unpacked()), with);
                length.take_back();
                assert_eq!((most(1), most_unpacked()), (1, crate::MAX_SVGZ));
                assert!(!count_file("b.svg", b"    "));
                assert_eq!(most(1), 1, "the drawing and this file are 10 bytes");
                // It is taken back already: nothing more goes.
                length.take_back();
                length.count();
                assert_eq!((most(1), most_unpacked()), (with_both, with.1));
                assert!(add_file("a.svg".into(), bytes).is_none(), "it is counted");
                // Its length can still be found and taken back, unlike that of a file kept for good.
                assert!(length_of(&"b.svg".into()).is_none() && length_of(&"own.svg".into()).is_none());
                length_of(&"a.svg".into()).unwrap().take_back();
                assert_eq!((most(1), most_unpacked()), (1, crate::MAX_SVGZ));
            });
        }
    }

    /// What was counted, and noted as short of room, after a time is gone once the drawing goes back to it.
    #[test]
    fn a_drawing_goes_back_to_what_was_counted_before() {
        in_small_chunks(|| {
            assert!(!count_file("a.svg", &[b' '; 10]));
            note_short(5, 1);
            let before = counted();
            assert!(!count_file("b.svg", &[b' '; 10]));
            note_short(6, 1);
            assert_eq!((most(1), SHORT.with_borrow(Vec::len)), (3, 2));
            before.restore();
            assert_eq!((most(1), SHORT.with_borrow(Vec::len)), (2, 1));
            assert!(!count_file("a.svg", &[b' '; 10]));
            assert_eq!(most(1), 2, "it is still counted");
            assert!(!count_file("b.svg", &[b' '; 10]));
            assert_eq!(most(1), 3, "it can be counted again");
        });
    }

    /// Each limit that something was short of can bring the second run: here the memory has room for one alone.
    #[test]
    fn any_limit_with_more_room_brings_a_second_run() {
        let runs = |limits: &[u64]| {
            let runs = Cell::new(0);
            let import = || {
                limits.iter().for_each(|&limit| note_short(limit, writable(limit)));
                count_file("a.svg", &[b' '; 10]);
                runs.set(runs.get() + 1);
                Ok::<_, ()>(())
            };
            let free = SPARE_MEMORY + 2 * WRITTEN_COPIES;
            let read = || reading("<svg/>", || with_room_of_files(import, |_, _| false));
            assert_eq!(with_free(Some(free), None, || with_chunks_of(10, 10, read)), Ok(()));
            runs.get()
        };
        assert_eq!([runs(&[1 << 40]), runs(&[1 << 40, 1])], [1, 2]);
    }

    /// The second run counts only when it gives something and loses nothing, and only linked files that make room
    /// bring it.
    #[test]
    fn a_failed_second_run_keeps_the_first_result() {
        let run = |linked: usize, second: Result<u8, u8>| {
            let runs = Cell::new(0);
            let result = with_free(Some(u64::MAX), None, || {
                with_chunks_of(10, 10, || {
                    reading("<svg/>", || {
                        let import = || {
                            note_short(1, 1);
                            count_file("a.svg", &vec![b' '; linked]);
                            runs.set(runs.get() + 1);
                            if runs.get() == 1 { Ok(1) } else { second }
                        };
                        with_room_of_files(import, |first, second| second < first)
                    })
                })
            });
            (result, runs.get())
        };
        assert_eq!([run(10, Ok(2)), run(10, Err(0)), run(1, Ok(2))], [(Ok(2), 2), (Ok(1), 2), (Ok(1), 1)]);
        assert_eq!(run(10, Ok(0)), (Ok(1), 2), "it lost something");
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
