//! AGD header, optional MacBinary and Macintosh chunk wrappers, zlib (or raw) record stream, name dictionary
//! and the record-type list. The drawing itself is parsed from the decompressed records.
//!
//! Versions 8 through 11 (MX) are read. Older FreeHand headers are recognised so they are not
//! handed to another importer, then refused.

use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::ops::Range;
use std::rc::Rc;

use flate2::read::ZlibDecoder;

use crate::Error;
use crate::cursor::{Cur, Phase};
use crate::macbinary;
use crate::records::{self, RawFile};
use crate::room::Room;

/// How much of a file is one chunk. [`Limits`] holds for each chunk ([`Limits::for_chunks`]).
pub const CHUNK_BYTES: u64 = 8_000_000;

/// Caps on untrusted sizes, for a file of one chunk ([`CHUNK_BYTES`]) or, after
/// [`Self::for_chunks`], of several. Past one of these the file is refused instead of allocating.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Bytes of the file, including any wrapper, AGD block, dictionary and record list.
    pub max_input: usize,
    /// Decompressed record stream of any file, however small. Also the budget for expanded
    /// paragraph text, run metadata and the storage needed to resolve UTF-16 offsets. A separate
    /// allowance of the same size covers layer labels, gradient stops and dash arrays, and
    /// another the image files joined from their pieces, which may also take as many bytes as the
    /// drawing stores for them.
    pub max_decompressed: usize,
    /// Decompressed record stream of a large file, which may pass `max_decompressed` up to 32
    /// times its compressed size. Pictures stored several times make such streams. Also the
    /// bytes compared to find pictures that are stored twice.
    pub max_stream: usize,
    pub max_records: usize,
    /// Names in the dictionary, which is one table however long the file is.
    pub max_dict: usize,
    /// List entries and property entries together. Each takes at least two bytes of the stream.
    pub max_entries: usize,
    /// Path nodes. Each takes 27 bytes of the stream. A file of less than 8 MB may have fewer:
    /// one for each of its bytes, or 2,000,000 when that is more.
    pub max_nodes: usize,
    /// The object-visit budget while the drawing is built: each child-list entry (including a
    /// zero id or one the cycle or depth check then skips) and each child of a compound path.
    /// The art in perspective envelopes has a budget of its own, a quarter as large.
    pub max_items: usize,
    /// Cubic segments materialized for paths and shapes, across the whole drawing. The art in
    /// perspective envelopes has a budget of its own, a quarter as large.
    /// One segment is three points. Charged before those points are allocated. A drawing that
    /// shows each path once needs at most one for each of its nodes, so a small file may have
    /// fewer in the same way.
    pub max_geometry: usize,
    /// Steps of the blends together.
    pub max_blend_steps: usize,
    pub max_depth: usize,
    pub max_string: usize,
    /// Bytes that the record stream, the records and the drawing may each take before
    /// `more_memory` is asked.
    pub unasked: u64,
    /// Whether this many bytes more may be taken. It is also asked for 0 bytes at times, and can
    /// then end the read. After `false` the read ends with an error that says the memory is full.
    pub more_memory: fn(u64) -> bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input: if SMALL_MEMORY { 64 << 20 } else { 512 << 20 },
            max_decompressed: 256 << 20,
            max_stream: if SMALL_MEMORY { 256 << 20 } else { 2 << 30 },
            max_records: 1_000_000,
            max_dict: 8_192,
            max_entries: 16_000_000,
            max_nodes: if SMALL_MEMORY { ANY_FILE_NODES } else { 8_000_000 },
            max_items: 2_000_000,
            max_geometry: if SMALL_MEMORY { ANY_FILE_NODES } else { 8_000_000 },
            max_blend_steps: 100_000,
            max_depth: 64,
            max_string: 1_048_576,
            unasked: 2 << 30,
            more_memory: |_| true,
        }
    }
}

/// A web page or a 32-bit app has at most 4 GiB of memory, and running out of it closes every
/// document.
const SMALL_MEMORY: bool = cfg!(target_pointer_width = "32");

/// The path nodes, and the segments built from them, of any drawing, however small its file. A
/// larger file may have up to one for each of its bytes.
const ANY_FILE_NODES: usize = 2_000_000;

/// How far a stream longer than [`Limits::max_decompressed`] may expand, as a multiple of its
/// compressed size, so that a small file cannot ask for [`Limits::max_stream`].
const MAX_EXPANSION: usize = 32;

impl Limits {
    /// These limits for a file of `chunks` chunks: each total is that many times as large. The limits
    /// of one table, one string and the nesting stay.
    #[must_use]
    pub fn for_chunks(self, chunks: usize) -> Self {
        let all = |limit: usize| limit.saturating_mul(chunks);
        Self {
            max_input: all(self.max_input),
            max_decompressed: all(self.max_decompressed),
            max_stream: all(self.max_stream),
            max_records: all(self.max_records),
            max_entries: all(self.max_entries),
            max_nodes: all(self.max_nodes),
            max_items: all(self.max_items),
            max_geometry: all(self.max_geometry),
            max_blend_steps: all(self.max_blend_steps),
            ..self
        }
    }

    /// The longest record stream read from `stored` bytes.
    fn stream_limit(&self, stored: usize) -> usize {
        self.max_stream.min(stored.saturating_mul(MAX_EXPANSION)).max(self.max_decompressed)
    }

    /// These limits for a file of `len` bytes, so that a small file cannot ask for all the nodes
    /// and segments a large one may.
    pub(crate) fn for_file(self, len: usize) -> Self {
        let paths = len.max(ANY_FILE_NODES);
        Self { max_nodes: self.max_nodes.min(paths), max_geometry: self.max_geometry.min(paths), ..self }
    }
}

/// Product version this reader will parse, or a label for a FreeHand it will not.
enum Class {
    /// FreeHand 8, 9, 10 or 11 (MX). The number is the product version.
    Supported(u16),
    /// Recognisable FreeHand whose layout this reader does not implement. `{n}` in the error.
    Unsupported(&'static str),
}

/// `AGD` plus a version digit, `FH3`, or an early magic, at `i`.
fn magic_at(bytes: &[u8], i: usize) -> bool {
    match bytes.get(i..i + 4) {
        Some(b) => classify(b).is_some(),
        None => false,
    }
}

fn classify(magic: &[u8]) -> Option<Class> {
    match magic.get(..4)? {
        b"acf3" => Some(Class::Unsupported("1")),
        b"FHD2" => Some(Class::Unsupported("2")),
        [b'F', b'H', b'3', _] => Some(Class::Unsupported("3")),
        [b'A', b'G', b'D', d] => match d {
            // Public headers: AGD1 is FreeHand 4 and FreeHand 5. The digit formula would call it 6.
            b'0' => Some(Class::Unsupported("5")),
            b'1' => Some(Class::Unsupported("4 or 5")),
            b'2' => Some(Class::Unsupported("7")),
            b'3' => Some(Class::Supported(8)),
            b'4' => Some(Class::Supported(9)),
            b'5' => Some(Class::Supported(10)),
            b'6' => Some(Class::Supported(11)),
            _ => None,
        },
        _ => None,
    }
}

/// `FreeHand10` or `FreeHand11` inside the first 24 bytes, when present. In a MacBinary header,
/// valid or not, those bytes hold the file's name, which says nothing about the contents.
fn product_text(bytes: &[u8]) -> bool {
    let head = bytes.get(..24).unwrap_or(bytes);
    head.windows(10).any(|w| w == b"FreeHand11" || w == b"FreeHand10") && !macbinary::has_name_field(bytes)
}

/// Header offset and declared payload length. A bounded probe can see the header
/// before it has the whole payload. Only the reader requires the complete chunk.
fn locate(bytes: &[u8]) -> Option<(usize, usize)> {
    if magic_at(bytes, 0) {
        return Some((0, bytes.len()));
    }
    if bytes.first().copied() != Some(0x1C) {
        return None;
    }
    let mut pos = 0usize;
    let mut chunks = 0u32;
    while chunks < 4096 && pos + 5 <= bytes.len() && pos <= (8 << 20) {
        if bytes.get(pos).copied() != Some(0x1C) {
            return None;
        }
        let op = u16::from_be_bytes([bytes.get(pos + 1).copied()?, bytes.get(pos + 2).copied()?]);
        let flag = bytes.get(pos + 3).copied()?;
        let len_b = usize::from(bytes.get(pos + 4).copied()?);
        pos += 5;
        let payload = if flag == 0x80 {
            if len_b != 4 || pos + 4 > bytes.len() {
                return None;
            }
            let n = u32::from_be_bytes([
                bytes.get(pos).copied()?,
                bytes.get(pos + 1).copied()?,
                bytes.get(pos + 2).copied()?,
                bytes.get(pos + 3).copied()?,
            ]);
            pos += 4;
            usize::try_from(n).ok()?
        } else {
            len_b
        };
        if op == 0x080A && payload >= 4 && magic_at(bytes, pos) {
            return Some((pos, payload));
        }
        if payload > bytes.len().saturating_sub(pos) {
            return None;
        }
        pos += payload;
        chunks += 1;
    }
    None
}

/// The drawing's own bytes: the data fork of a MacBinary file, or all of `bytes`.
fn without_macbinary(bytes: &[u8]) -> &[u8] {
    macbinary::data_fork(bytes).unwrap_or(bytes)
}

/// A file signature, independent of any product name: bare, chunk-wrapped, or either of those in
/// a MacBinary file.
pub fn has_header(bytes: &[u8]) -> bool {
    let bytes = without_macbinary(bytes);
    bytes.starts_with(b"ALDUS LZW") || locate(bytes).is_some()
}

/// Whether `bytes` is recognisably FreeHand, including versions this reader refuses.
pub fn is_freehand(bytes: &[u8]) -> bool {
    // A MacBinary header holds the file's name, which is not the product text.
    product_text(without_macbinary(bytes)) || has_header(bytes)
}

fn unsupported(n: &str) -> Error {
    // The same sentence is returned as `Err(format!(...))` below so the i18n scan sees it.
    format!("unsupported FreeHand version {n}: VectorCraft opens FreeHand 8 to MX (11); open it in a newer FreeHand and save, or export it as EPS, PDF or AI").into()
}

/// How many bytes a buffer that holds `held` grows by to take `n` more: it doubles, and from 256 MiB
/// on it grows by a quarter.
fn growth(held: usize, n: usize) -> usize {
    if held < 256 << 20 { held.max(n) } else { (held / 4).max(n) }
}

fn inflate(data: impl Read, max: usize, room: &mut Room) -> Result<Vec<u8>, Error> {
    let mut dec = ZlibDecoder::new(data);
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = match dec.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                return Err("the FreeHand file is cut off in its compressed data".into());
            }
            Err(e) if matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::InvalidData) => {
                return Err("the FreeHand file's compressed data is damaged".into());
            }
            // The file itself could not be read.
            Err(e) => return Err(e.to_string().into()),
        };
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > max {
            return Err("the FreeHand file decompresses past the safety limit".into());
        }
        let chunk = buf.get(..n).ok_or_else(|| Error::new("the FreeHand file's compressed data is damaged"))?;
        if out.capacity() - out.len() < n {
            let more = growth(out.len(), n).min(max - out.len());
            room.grow(out.len(), more)?;
            out.try_reserve_exact(more).map_err(|_| crate::no_memory())?;
        }
        out.extend_from_slice(chunk);
    }
    Ok(out)
}

/// Visits the type names in the dictionary.
fn visit_dict(
    c: &mut Cur<'_>,
    count: usize,
    version: u16,
    limits: &Limits,
    mut visit: impl FnMut(u16, &[u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    let _gap = c.u16()?;
    for _ in 0..count {
        let id = c.u16()?;
        if version <= 8 {
            c.skip(2)?;
        }
        let name = c.cstr(limits.max_string)?;
        if version <= 8 {
            // Two further C strings (often short). Their text is not a type name.
            let _ = c.cstr(limits.max_string)?;
            let _ = c.cstr(limits.max_string)?;
        }
        visit(id, name)?;
    }
    Ok(())
}

/// A complete input needs a dictionary and a nonempty record list to outrank PICT.
pub fn has_drawing_structure(bytes: &[u8]) -> bool {
    drawing_structure(bytes) == Structure::Complete
}

/// During acquisition, a supported header can still lead to a drawing if the
/// probe stops inside the block, dictionary or type list. Do not read on to find out.
pub fn may_be_drawing(prefix: &[u8]) -> bool {
    drawing_structure(prefix) != Structure::Invalid
}

/// Whether `prefix` starts with a chunk, as a wrapped drawing does. The drawing's own chunk can come
/// after the end of `prefix`, so a prefix can show another format that only the whole file rules out.
pub fn may_wrap_drawing(prefix: &[u8]) -> bool {
    match without_macbinary(prefix) {
        // A long chunk gives its length in four bytes.
        [0x1C, _, _, 0x80, size, ..] => *size == 4,
        [first, ..] => *first == 0x1C,
        [] => false,
    }
}

#[derive(PartialEq, Eq)]
enum Structure {
    Invalid,
    Incomplete,
    Complete,
}

/// Check the container without inflating records or building a document.
fn drawing_structure(bytes: &[u8]) -> Structure {
    let limits = Limits::default();
    // Hosts can also supply a whole buffer, which is one chunk where memory is small.
    let probed = if SMALL_MEMORY { bytes.get(..=limits.max_input).unwrap_or(bytes) } else { bytes };
    let bytes = without_macbinary(probed);
    let Some((start, len)) = locate(bytes) else { return Structure::Invalid };
    let Some(file) = bytes.get(start..) else { return Structure::Invalid };
    let Some(Class::Supported(version)) = classify(file) else { return Structure::Invalid };
    let Some(length) = file.get(8..12).and_then(|b| b.try_into().ok()) else { return Structure::Incomplete };
    let offset = u32::from_be_bytes(length) as usize;
    if offset <= 12 {
        return Structure::Invalid;
    }
    if len > file.len() || offset > file.len() {
        return Structure::Incomplete;
    }
    let mut tail = Cur::phased(&file[offset..], Phase::Dict);
    let Ok(count) = tail.u16().map(usize::from) else { return Structure::Incomplete };
    if count == 0 || count > limits.max_dict {
        return Structure::Invalid;
    }
    // One bit per possible u16 type id, independent of the claimed counts.
    let mut named = [0u64; 1024];
    let bit = |id: u16| (usize::from(id) / 64, 1u64 << (id % 64));
    let remember = |id, name: &[u8]| {
        if !name.is_empty() {
            let (word, mask) = bit(id);
            named[word] |= mask;
        }
        Ok(())
    };
    if visit_dict(&mut tail, count, version, &limits, remember).is_err() {
        // A missing NUL after a full string allowance cannot be repaired by more input.
        return if tail.remaining() >= limits.max_string { Structure::Invalid } else { Structure::Incomplete };
    }
    let Ok(count) = tail.u32() else { return Structure::Incomplete };
    if count == 0 {
        return Structure::Invalid;
    }
    // How many records the file may have follows from its length, which a prefix doesn't tell. The loop
    // ends where the bytes do.
    for _ in 0..count {
        let Ok(id) = tail.u16() else { return Structure::Incomplete };
        let (word, mask) = bit(id);
        if named[word] & mask == 0 {
            return Structure::Invalid;
        }
    }
    Structure::Complete
}

/// What the header says about the drawing and where its parts are in the file.
struct Header {
    /// The product version, 8 to 11.
    version: u16,
    /// The record stream as the file stores it.
    stored: Range<usize>,
    /// Where the dictionary and the record list, which follow the stream, end at the latest.
    end: usize,
}

/// Whether `head`, the first bytes of a file, reaches past the drawing's header.
fn holds_header(head: &[u8]) -> bool {
    let bytes = without_macbinary(head);
    locate(bytes).is_some_and(|(start, _)| bytes.len() - start >= 12)
}

/// The header of a file of `len` bytes. `head` is the whole file, or its first bytes when they
/// reach past the header ([`holds_header`]).
fn header(head: &[u8], len: usize, limits: &Limits) -> Result<Header, Error> {
    if len == 0 {
        return Err("the FreeHand file is empty".into());
    }
    if len > limits.max_input {
        return Err("the FreeHand file is larger than can be read".into());
    }
    let fork = macbinary::data_fork_range(head, len).unwrap_or(0..len);
    let bytes = without_macbinary(head);
    if bytes.starts_with(b"ALDUS LZW") {
        return Err(unsupported("1"));
    }
    let Some((start, _)) = locate(bytes).filter(|&(pos, payload)| payload <= fork.len() - pos) else {
        if product_text(bytes) || fork.len() < 4 {
            return Err("the FreeHand file is cut off in the header".into());
        }
        return Err("not a FreeHand file".into());
    };
    let file = bytes.get(start..).ok_or_else(|| Error::new("not a FreeHand file"))?;
    let magic = file.get(..4).ok_or_else(|| Error::new("the FreeHand file is cut off in the header"))?;
    let version = match classify(magic) {
        Some(Class::Supported(v)) => v,
        Some(Class::Unsupported(n)) => {
            return Err(format!("unsupported FreeHand version {n}: VectorCraft opens FreeHand 8 to MX (11); open it in a newer FreeHand and save, or export it as EPS, PDF or AI").into());
        }
        None => return Err("not a FreeHand file".into()),
    };
    if file.len() < 12 {
        return Err("the FreeHand file is cut off in the header".into());
    }
    let mut c = Cur::phased(file, Phase::Header);
    c.skip(4)?;
    let _unidentified = c.u32()?;
    let data_len = usize::try_from(c.u32()?).map_err(|_| Error::new("the FreeHand file is larger than can be read"))?;
    if data_len < 12 {
        return Err("the FreeHand file is cut off in the header".into());
    }
    if data_len > limits.max_input {
        return Err("the FreeHand file is larger than can be read".into());
    }
    let start = fork.start + start;
    if fork.end - start < data_len {
        return Err("the FreeHand file's data block runs past the end of the file".into());
    }
    Ok(Header { version, stored: start + 12..start + data_len, end: fork.end })
}

/// The drawing in `bytes`, a whole file.
pub(crate) fn open(bytes: &[u8], limits: &Limits) -> Result<RawFile, Error> {
    let Header { version, stored, end } = header(bytes, bytes.len(), limits)?;
    let payload = bytes.get(stored.clone()).ok_or_else(|| Error::new("the FreeHand file is cut off in the header"))?;
    // Version 9 and later store zlib here. Older files store the records raw, so the
    // payload slice is the stream: nothing is copied before the records are parsed.
    let max_stream = limits.stream_limit(payload.len());
    let inflated = if version >= 9 { Some(Rc::new(inflate(payload, max_stream, &mut Room::new(limits))?)) } else { None };
    if inflated.is_none() && payload.len() > max_stream {
        return Err("the FreeHand file decompresses past the safety limit".into());
    }
    let tail = bytes.get(stored.end..end).ok_or_else(|| Error::new("the FreeHand file is cut off in the dictionary"))?;
    let (types, room) = record_types(tail, version, limits)?;
    let body = match &inflated {
        Some(stream) => Cur::shared(stream),
        None => Cur::new(payload),
    };
    parse(body, types, version, limits, room)
}

/// [`open`] of a file of `len` bytes that starts with `head`, whose bytes from an offset on `from`
/// reads. The compressed stream is decompressed as it is read, so it is never held beside the
/// records. A file whose header is past `head` is read whole.
pub(crate) fn open_parts<R: Read>(head: &[u8], len: usize, from: impl Fn(u64) -> R, limits: &Limits) -> Result<RawFile, Error> {
    if len > limits.max_input {
        return Err("the FreeHand file is larger than can be read".into());
    }
    if head.len() >= len {
        return open(head, limits);
    }
    if !holds_header(head) {
        return open(&read_part(from(0), len, &mut Room::new(limits))?, limits);
    }
    let room = &mut Room::new(limits);
    let Header { version, stored, end } = header(head, len, limits)?;
    let max_stream = limits.stream_limit(stored.len());
    let part = from(stored.start as u64);
    let stream = if version >= 9 {
        inflate(Plain(part.take(stored.len() as u64)), max_stream, room)?
    } else if stored.len() > max_stream {
        return Err("the FreeHand file decompresses past the safety limit".into());
    } else {
        read_part(part, stored.len(), room)?
    };
    let rest = end - stored.end;
    let mut len = rest.min(TAIL);
    let (types, room) = loop {
        let tail = read_part(from(stored.end as u64), len, room)?;
        match record_types(&tail, version, limits) {
            // The dictionary or the list goes on past this part.
            Err(e) if len < rest && ends_early(&e) => {
                room.give(len as u64);
                len = rest.min(len.saturating_mul(2));
            }
            types => break types?,
        }
    };
    parse(Cur::shared(&Rc::new(stream)), types, version, limits, room)
}

/// Whether `error` is that of [`record_types`] for bytes that end inside the dictionary or the list.
fn ends_early(error: &Error) -> bool {
    matches!(error.0.as_str(), "the FreeHand file is cut off in the dictionary" | "the FreeHand file is cut off in the record list")
}

/// A file whose read errors, other than an interruption, all have the kind [`ErrorKind::Other`], which [`inflate`] tells from the
/// errors of the compressed data.
struct Plain<R>(R);

impl<R: Read> Read for Plain<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(out).map_err(|e| if e.kind() == ErrorKind::Interrupted { e } else { std::io::Error::other(e) })
    }
}

/// How much of what follows the record stream is read at first. It is more than the dictionary and the
/// record list take in most files, and leaves out a long trailer after them.
const TAIL: usize = 4 << 20;

/// The next `len` bytes of `file`, all of which it has, charged to `room`.
fn read_part(file: impl Read, len: usize, room: &mut Room) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    room.take(len as u64)?;
    out.try_reserve_exact(len).map_err(|_| crate::no_memory())?;
    file.take(len as u64).read_to_end(&mut out).map_err(|e| Error::new(e.to_string()))?;
    if out.len() < len {
        return Err("the FreeHand file's data block runs past the end of the file".into());
    }
    Ok(out)
}

/// The type of each record and the remaining memory budget for parsing the records.
fn record_types(tail: &[u8], version: u16, limits: &Limits) -> Result<(Vec<Rc<str>>, Room), Error> {
    let mut tail = Cur::phased(tail, Phase::Dict);
    let count = usize::from(tail.u16()?);
    if count > limits.max_dict {
        return Err("the FreeHand file claims a dictionary larger than can be read".into());
    }
    let mut room = Room::new(limits);
    let mut dict = HashMap::new();
    visit_dict(&mut tail, count, version, limits, |id, name| {
        if let std::collections::hash_map::Entry::Vacant(entry) = dict.entry(id) {
            // Each invalid UTF-8 chunk becomes a three-byte replacement character.
            let bytes = name.utf8_chunks().map(|part| part.valid().len() + 3 * usize::from(!part.invalid().is_empty())).sum::<usize>();
            room.take(bytes as u64)?;
            entry.insert(Rc::<str>::from(String::from_utf8_lossy(name).as_ref()));
        }
        Ok(())
    })?;
    tail.set_phase(Phase::List);
    let rec_count = usize::try_from(tail.u32()?).map_err(|_| Error::new("the FreeHand file claims more records than can be read"))?;
    if rec_count > limits.max_records {
        return Err("the FreeHand file claims more records than can be read".into());
    }
    let mut types = Vec::new();
    // Each record takes two bytes of the list, so a damaged count takes no memory for more than those.
    let slots = rec_count.min(tail.remaining() / 2);
    room.take_all::<Rc<str>>(slots)?;
    types.try_reserve_exact(slots).map_err(|_| crate::no_memory())?;
    for _ in 0..rec_count {
        let id = tail.u16()?;
        let name = dict.get(&id).cloned().ok_or_else(crate::unknown_size)?;
        types.push(name);
    }
    // Anything after the list (a `FlateDecode` trailer, when present) is not the drawing.
    Ok((types, room))
}

/// The records of `types` in `body`, the decompressed stream, and the references after them.
fn parse(mut body: Cur<'_>, types: Vec<Rc<str>>, version: u16, limits: &Limits, room: Room) -> Result<RawFile, Error> {
    let recs = records::parse(&mut body, &types, version, limits, room)?;
    let (block_id, props_id, fallback) = read_tail(body.rest(), types.len())?;
    Ok(RawFile { version, recs, names: types, block_id, props_id, fallback })
}

/// Document-level references in the unlisted tail use the same encoding as record ids.
type DocumentTail = (u32, u32, Option<(f64, f64)>);

fn read_tail(data: &[u8], records: usize) -> Result<DocumentTail, Error> {
    let mut tail = Cur::new(data);
    // An id here may name no record: the drawing then opens with a warning. So the record count
    // only decides whether a word below 0xFFFF can start an id.
    tail.set_max_id(if records > 0x1_FF00 { usize::MAX } else { 0x1_FF00 });
    let block = if tail.remaining() == 0 { 0 } else { tail.id()? };
    let props = if tail.remaining() == 0 { 0 } else { tail.id()? };
    let fallback = (|| {
        let _ = tail.id().ok()?;
        tail.skip(20).ok()?;
        let width = tail.fixed().ok()?;
        let height = tail.fixed().ok()?;
        (width > 0.0 && height > 0.0 && width < 1.0e7 && height < 1.0e7).then_some((width, height))
    })();
    Ok((block, props, fallback))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_large_file_may_pass_the_decompressed_limit() {
        let limits = Limits { max_decompressed: 1_000, max_stream: 10_000, ..Limits::default() };
        assert_eq!(limits.stream_limit(0), 1_000);
        assert_eq!(limits.stream_limit(31), 1_000);
        assert_eq!(limits.stream_limit(100), 3_200);
        assert_eq!(limits.stream_limit(usize::MAX), 10_000);
        assert_eq!(Limits { max_stream: 0, ..limits }.stream_limit(usize::MAX), 1_000);
    }

    #[test]
    fn only_a_large_file_may_have_all_the_nodes_and_segments() {
        let limits = Limits { max_nodes: 8_000_000, max_geometry: 6_000_000, ..Limits::default() };
        let of = |len| {
            let file = limits.for_file(len);
            (file.max_nodes, file.max_geometry)
        };
        assert_eq!(of(0), (2_000_000, 2_000_000));
        assert_eq!(of(2_000_001), (2_000_001, 2_000_001));
        assert_eq!(of(7_000_000), (7_000_000, 6_000_000));
        assert_eq!(of(usize::MAX), (8_000_000, 6_000_000));
        let tight = Limits { max_nodes: 5, max_geometry: 7, ..limits }.for_file(100);
        assert_eq!((tight.max_nodes, tight.max_geometry), (5, 7), "a lower limit stays");
    }

    #[test]
    fn every_total_grows_with_the_chunks_of_a_file() {
        let one = Limits::default();
        let three = one.for_chunks(3).for_file(3 * CHUNK_BYTES as usize);
        let totals = |l: &Limits| {
            let bytes = [l.max_input, l.max_decompressed, l.max_stream];
            let counts = [l.max_records, l.max_entries, l.max_items, l.max_blend_steps];
            (bytes, counts)
        };
        let (bytes, counts) = totals(&one);
        assert_eq!(totals(&three), (bytes.map(|n| n.saturating_mul(3)), counts.map(|n| n * 3)));
        if !SMALL_MEMORY {
            assert_eq!((three.max_nodes, three.max_geometry), (24_000_000, 24_000_000), "one for each byte of the file");
        }
        assert_eq!((three.max_dict, three.max_string, three.max_depth), (one.max_dict, one.max_string, one.max_depth));
        // The stream of a large file is held only to how far it expands.
        let small = Limits { max_decompressed: 1_000, max_stream: 10_000, ..one };
        assert_eq!(small.for_chunks(8).stream_limit(2_000), 64_000);
        assert_eq!(small.for_chunks(usize::MAX).stream_limit(2_000), usize::MAX, "no total overflows");
    }

    #[test]
    fn a_stream_that_grows_past_the_memory_is_not_held() {
        use std::io::Write as _;
        let refuse = Limits { unasked: 100_000, more_memory: |_| false, ..Limits::default() };
        for (len, fits) in [(50_000, true), (300_000, false)] {
            let mut zip = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            zip.write_all(&vec![7; len]).unwrap();
            let read = inflate(zip.finish().unwrap().as_slice(), usize::MAX, &mut Room::new(&refuse));
            assert_eq!(read, if fits { Ok(vec![7; len]) } else { Err(crate::no_memory()) }, "{len} bytes");
        }
        let mut zip = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        zip.write_all(&[7; 24_576]).unwrap();
        let tight = inflate(zip.finish().unwrap().as_slice(), 24_576, &mut Room::new(&refuse)).unwrap();
        assert_eq!(tight.capacity(), 24_576, "the buffer does not grow past the limit");
        assert_eq!([growth(0, 9), growth(100, 9), growth(400 << 20, 9)], [9, 100, 100 << 20]);
    }

    #[test]
    fn the_records_and_the_bytes_of_a_file_ask_for_memory() {
        let refuse = Limits { unasked: 0, more_memory: |_| false, ..Limits::default() };
        let file = crate::synth::demo_at(8);
        assert_eq!(open(&file, &refuse).err(), Some(crate::no_memory()), "the records of a stream that is not compressed");
        assert_eq!(read_part(file.as_slice(), 4, &mut Room::new(&refuse)), Err(crate::no_memory()));
        assert_eq!(read_part(file.as_slice(), 4, &mut Room::new(&Limits::default())), Ok(b"AGD3".to_vec()));
    }

    #[test]
    fn the_record_types_are_charged_once_before_parsing() {
        let tail = b"\0\x02\0\0\0\x01MName\0\0\x01Ignored\0\0\0\0\x01\0\x01";
        let name = b"MName".len() as u64;
        let slot = size_of::<Rc<str>>() as u64;
        let limits = |unasked| Limits { unasked, more_memory: |_| false, ..Limits::default() };
        assert_eq!(record_types(&tail[..tail.len() - 6], 9, &limits(name - 1)).err(), Some(crate::no_memory()));
        assert_eq!(record_types(tail, 9, &limits(name + slot - 1)).err(), Some(crate::no_memory()));

        let limits = limits(name + slot + size_of::<records::Rec>() as u64);
        let (types, room) = record_types(tail, 9, &limits).unwrap();
        let raw = parse(Cur::new(&[0; 4]), types, 9, &limits, room).unwrap();
        assert_eq!(raw.recs.len(), 1);
    }

    #[test]
    fn document_tail_accepts_extended_root_ids_and_keeps_page_size() {
        let mut tail = vec![0xff, 0xff, 0xf0, 0x00, 0xff, 0xff, 0xef, 0xff, 0xff, 0xff, 0xef, 0xfe];
        tail.extend_from_slice(&[0; 20]);
        tail.extend_from_slice(&(400_i32 << 16).to_be_bytes());
        tail.extend_from_slice(&(200_i32 << 16).to_be_bytes());
        assert_eq!(read_tail(&tail, 5).unwrap(), (69_376, 69_377, Some((400.0, 200.0))));
    }
    #[test]
    fn a_document_tail_word_below_0xffff_is_plain_in_a_small_file() {
        let tail = [0xff, 0xfe, 0, 7];
        assert_eq!(read_tail(&tail, 5).unwrap(), (0xFFFE, 7, None));
        for records in [0x1_FF01, 0x2_FF00] {
            assert_eq!(read_tail(&tail, records).unwrap(), (0x2_FEF9, 0, None), "{records} records");
        }
    }
    #[test]
    fn optional_document_tail_refuses_partial_started_references() {
        assert!(read_tail(&[], 5).is_ok());
        assert!(read_tail(&[0, 1], 5).is_ok());
        for bytes in [&[0][..], &[0xff, 0xff], &[0, 1, 0], &[0, 1, 0xff, 0xff], &[0, 1, 0xff, 0xff, 0]] {
            assert!(read_tail(bytes, 5).is_err());
        }
    }
}
