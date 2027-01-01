//! Reading a file: its JSON, then the entries of the data after it (v4) one by one. A compressed
//! file is unpacked as a stream: the JSON into one buffer, each entry straight into its own, so
//! the file is never held unpacked as a whole. An uncompressed file on disk is read the same way,
//! part by part, and not held as a whole either. Limits apply per part ([`crate::MAX_JSON`], [`MAX_BLOB`],
//! [`crate::MAX_BLOBS`], or the smaller [`ReadCaps`] a reader gives), guarding against decompression bombs.
//! A compressed file may unpack to the first three once for each [`COMPRESSED_CHUNK`] of its size, as far
//! as the free memory has room.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read};
use std::sync::Arc;

use craft_vectorcraft_format::{Entries, marker_at, split_tail};
use flate2::read::GzDecoder;
use vectorcraft_doc::source::{Chunks, Source, SourceError, SourceReader, need_memory};

use crate::{BLOB_MAGIC, COMPRESSED_CHUNK, FormatError, MAX_BLOB, MAX_BLOBS, MAX_JSON, MAX_UNPACKED, ReadCaps, is_compressed};

/// Bytes unpacked at a time while looking for the end of the JSON.
const CHUNK: u64 = 64 << 10;
/// Bytes of an uncompressed file on disk read at a time while looking for the end of the JSON.
const DISK_CHUNK: u64 = 1 << 20;
/// Most bytes reserved for an entry before any of it is unpacked.
const RESERVE_MAX: usize = 64 << 20;

/// Keep source errors and work limits separate from gzip errors.
fn damaged(e: io::Error) -> FormatError {
    match e.downcast::<SourceError>() {
        Ok(e) => e.into(),
        Err(e) if e.kind() == io::ErrorKind::OutOfMemory => SourceError::Memory.into(),
        Err(e) => e.downcast::<FormatError>().unwrap_or_else(|e| FormatError::NotVectorcraft(format!("damaged compressed data: {e}"))),
    }
}

/// An entry's bytes (`None`: the data ends before it), shared by the entries naming them.
pub(crate) type Entry = Option<Arc<Vec<u8>>>;

/// The most bytes a part of a file may take.
#[derive(Clone, Copy)]
struct Most {
    /// Without a look at the free memory.
    first: u64,
    /// In all.
    all: u64,
}

impl Most {
    /// At most `max` bytes, whatever memory is free.
    const fn of(max: u64) -> Self {
        Self { first: max, all: max }
    }

    /// `limit` bytes for each of `chunks`.
    fn each(limit: u64, chunks: Chunks) -> Self {
        Self { first: limit, all: chunks.most(limit) }
    }

    /// Returns how many bytes the next read may add. At the first chunk's limit, or when the
    /// buffer needs to grow past it, checks for another byte before checking free memory.
    /// Returns zero at the end of the stream and appends the probe byte only after the check.
    fn make_room(self, r: &mut impl Read, buf: &mut Vec<u8>, step: u64) -> io::Result<u64> {
        let len = buf.len() as u64;
        if self.all == self.first {
            return Ok(step);
        }
        if len < self.first {
            return Ok(step.min(self.first - len));
        }
        if len > self.first && (buf.capacity() - buf.len()) as u64 >= step {
            return Ok(step);
        }
        let mut next = Vec::new();
        if r.by_ref().take(1).read_to_end(&mut next)? == 0 {
            return Ok(0);
        }
        let more = (len / 4).max(step);
        // The bytes read so far may be copied to where there is room for all of them.
        need_memory(len.saturating_add(more)).map_err(io::Error::other)?;
        usize::try_from(more).ok().and_then(|more| buf.try_reserve_exact(more).ok()).ok_or_else(|| io::Error::other(SourceError::Memory))?;
        buf.append(&mut next);
        Ok(step)
    }
}

/// The most bytes that one chunk of a compressed file may unpack to.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// The JSON before the blob marker.
    pub(crate) json: u64,
    /// All of a file without the marker after its JSON.
    pub(crate) whole: u64,
    /// One entry of the data after the JSON.
    pub(crate) blob: u64,
    /// All the entries together.
    pub(crate) blobs: u64,
    /// The compressed bytes that make a chunk. `u64::MAX` takes every file as one.
    pub(crate) chunk: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { json: MAX_JSON, whole: MAX_UNPACKED, blob: MAX_BLOB, blobs: MAX_BLOBS, chunk: COMPRESSED_CHUNK }
    }
}

impl Limits {
    /// The limits when every file is one chunk whose JSON, and the data after it, take at most `max` bytes.
    pub(crate) fn capped(max: u64) -> Self {
        let all = Self::default();
        Self { json: all.json.min(max), whole: all.whole.min(max), blobs: all.blobs.min(max), chunk: u64::MAX, ..all }
    }
}

/// A file opened for reading: its JSON, and where the data after it is.
pub(crate) struct Unpacked<'a> {
    json: Json<'a>,
    tail: Tail<'a>,
    /// Most bytes one entry after the JSON of a compressed file may have ([`MAX_BLOB`] for each chunk).
    max_blob: Most,
    /// Most bytes the entries after the JSON may have together ([`MAX_BLOBS`] for each chunk unless
    /// capped).
    max_blobs: Most,
    /// Work limit for entry reads and restarts ([`MAX_WORK`] for each chunk unless capped).
    max_work: u64,
    /// Must a streamed file's data after the JSON end within `max_blobs` bytes
    /// ([`Self::within_capped`])?
    capped: bool,
}

enum Json<'a> {
    Borrowed(&'a [u8]),
    Owned(Vec<u8>),
    /// Unpacked whole (a compressed file whose JSON isn't followed by the marker where the writer
    /// puts it): `buf[..json]` is the JSON ([`Tail::Whole`] says where the data after it is).
    Whole {
        buf: Vec<u8>,
        json: usize,
    },
}

enum Tail<'a> {
    /// The data after the JSON, in memory (an uncompressed file, or one unpacked whole).
    Slice {
        bytes: &'a [u8],
        limit: Option<u64>,
    },
    /// In memory, in [`Json::Whole`]'s buffer from this offset.
    Whole(usize),
    /// Still to unpack from `file`: it starts at `at` in the unpacked stream; `read` holds what
    /// was unpacked past the marker already, and `rest` the stream from there.
    Stream {
        file: Source<'a>,
        at: u64,
        read: Vec<u8>,
        rest: Box<GzDecoder<SourceReader<'a>>>,
    },
    /// Still to read from `file`, uncompressed: from `at` to its end.
    Parts {
        file: Source<'a>,
        at: u64,
    },
    None,
}

impl<'a> Unpacked<'a> {
    /// Open `bytes` (compressed or not), within the default caps ([`crate::MAX_JSON`] for the JSON
    /// part).
    #[cfg(test)]
    pub(crate) fn new(bytes: &'a [u8]) -> Result<Self, FormatError> {
        Self::open(bytes, ReadCaps::default())
    }

    /// Open `bytes` with the JSON part capped at `max_json` bytes instead of [`crate::MAX_JSON`],
    /// so the cap is exercised wherever the test runs: a compressed file's JSON is deserialized
    /// into a document several times its size, and the cap is what keeps that off the address
    /// space (#3587).
    #[cfg(test)]
    fn within(bytes: &'a [u8], max_json: u64) -> Result<Self, FormatError> {
        Self::of_within(Source::Borrowed(bytes), Limits { json: max_json, ..Limits::default() })
    }

    /// Open `file` (compressed or not), in memory or on disk. A compressed file may unpack to the
    /// default caps once for each [`COMPRESSED_CHUNK`] of its size.
    pub(crate) fn of(file: Source<'a>) -> Result<Self, FormatError> {
        Self::of_within(file, Limits::default())
    }

    /// [`Self::of`], with each chunk of a compressed file kept within `limits`.
    pub(crate) fn of_within(file: Source<'a>, limits: Limits) -> Result<Self, FormatError> {
        let chunks = Chunks::of(file.len(), limits.chunk);
        let (json, tail) = Self::split(file, Most::each(limits.json, chunks), Most::each(limits.whole, chunks))?;
        let work = limits.json.saturating_add(limits.blobs).min(MAX_WORK);
        Ok(Self {
            json,
            tail,
            max_blob: Most::each(limits.blob, chunks),
            max_blobs: Most::each(limits.blobs, chunks),
            max_work: chunks.most(work),
            capped: false,
        })
    }

    /// Open `bytes` (compressed or not) within `caps` (each at most its default): the JSON part
    /// unpacks to at most `caps.json` bytes, and the entries after it are read within
    /// `caps.blobs` ([`Self::entries`]). An uncompressed file's JSON is already in memory, so the
    /// default cap doesn't apply to it, but a tighter one does: the document read from it is
    /// several times its size. With the default caps, [`Self::of`] opens the file.
    pub(crate) fn open(bytes: &'a [u8], caps: ReadCaps) -> Result<Self, FormatError> {
        let caps = caps.within_defaults();
        if caps == ReadCaps::default() {
            return Self::of(Source::Borrowed(bytes));
        }
        if !is_compressed(bytes) && caps.json < MAX_JSON && split_tail(bytes).0.len() as u64 > caps.json {
            return Err(FormatError::TooBig);
        }
        // Without a recognized marker, the data may all be JSON. Its cap must hold even
        // when the blob budget is larger.
        let (json, mut tail) = Self::split(Source::Borrowed(bytes), Most::of(caps.json), Most::of(MAX_UNPACKED.min(caps.json)))?;
        if let Tail::Slice { limit, .. } = &mut tail {
            *limit = (caps.blobs < MAX_BLOBS).then_some(caps.blobs);
        }
        Ok(Self { json, tail, max_blob: Most::of(MAX_BLOB), max_blobs: Most::of(caps.blobs), max_work: caps.blobs, capped: true })
    }

    /// Open bytes, with a compressed file that lacks the marker after its JSON (unpacked
    /// whole) capped at `max_whole` bytes instead of [`MAX_UNPACKED`], the entries after the JSON
    /// at `max_blobs` bytes together instead of [`MAX_BLOBS`], and the bytes unpacked to find them
    /// at `max_json` and `max_blobs` together instead of [`MAX_WORK`], which also counts the
    /// compressed bytes that a restart reads again. A streamed file whose data
    /// after the JSON unpacks to more than `max_blobs` bytes is refused when its entries are read.
    pub(crate) fn within_capped(bytes: &'a [u8], max_json: u64, max_whole: u64, max_blobs: u64) -> Result<Self, FormatError> {
        let (json, tail) = Self::split(Source::Borrowed(bytes), Most::of(max_json), Most::of(max_whole))?;
        let max_work = max_json.saturating_add(max_blobs).min(MAX_WORK);
        Ok(Self { json, tail, max_blob: Most::of(MAX_BLOB), max_blobs: Most::of(max_blobs), max_work, capped: true })
    }

    /// The JSON of `file` and where the data after it is, within `max_json` and `max_whole` when it
    /// is compressed.
    fn split(file: Source<'a>, max_json: Most, max_whole: Most) -> Result<(Json<'a>, Tail<'a>), FormatError> {
        if !is_compressed(file.head()) {
            return if matches!(file, Source::File(_)) { Self::split_on_disk(file) } else { Ok(Self::split_in_memory(file)) };
        }
        let mut dec = GzDecoder::new(file.reader(0));
        let (mut buf, nul) = up_to_marker(&mut dec, CHUNK, max_json).map_err(|e| e.map_or(FormatError::TooBig, damaged))?;
        if !nul {
            // No NUL, so no marker: all of it is JSON.
            if buf.len() as u64 > max_json.all {
                return Err(FormatError::TooBig);
            }
            return Ok((Json::Owned(buf), Tail::None));
        }
        // The marker where the writer puts it, right after the JSON's last byte: what is unpacked
        // so far reaches past it.
        if let Some(end) = marker_at(&buf) {
            if end as u64 > max_json.all {
                return Err(FormatError::TooBig);
            }
            let read = buf.split_off(end + BLOB_MAGIC.len());
            buf.truncate(end);
            let at = (end + BLOB_MAGIC.len()) as u64;
            return Ok((Json::Owned(buf), Tail::Stream { file, at, read, rest: Box::new(dec) }));
        }
        // Anything else (hand-made or damaged files) is unpacked whole and split as an
        // uncompressed file is.
        read_whole(&mut dec, &mut buf, max_whole)?;
        let (json, tail) = split_tail(&buf);
        let (json, tail) = (json.len(), buf.len() - tail.len());
        Ok((Json::Whole { buf, json }, Tail::Whole(tail)))
    }

    /// The JSON and the data after it of an uncompressed file in memory.
    fn split_in_memory(file: Source<'a>) -> (Json<'a>, Tail<'a>) {
        let (json, tail) = split_tail(file.head());
        (Json::Borrowed(json), Tail::Slice { bytes: tail, limit: None })
    }

    /// The JSON of an uncompressed file on disk, read up to the marker after it, and where the data
    /// after that is.
    fn split_on_disk(file: Source<'a>) -> Result<(Json<'a>, Tail<'a>), FormatError> {
        let read = up_to_marker(&mut file.reader(0), DISK_CHUNK, Most::of(u64::MAX));
        let (mut buf, nul) = read.map_err(|e| e.map_or(FormatError::TooBig, |e| SourceError::from(e).into()))?;
        if !nul {
            return Ok((Json::Owned(buf), Tail::Parts { file, at: file.len() }));
        }
        if let Some(end) = marker_at(&buf) {
            buf.truncate(end);
            return Ok((Json::Owned(buf), Tail::Parts { file, at: (end + BLOB_MAGIC.len()) as u64 }));
        }
        // The marker isn't where the writer puts it (a hand-made or damaged file): split as one in
        // memory is.
        drop(buf);
        Ok(Self::split_in_memory(file.whole()?))
    }

    /// The JSON text.
    pub(crate) fn json(&self) -> &[u8] {
        match &self.json {
            Json::Borrowed(j) => j,
            Json::Owned(j) => j,
            Json::Whole { buf, json, .. } => buf.get(..*json).unwrap_or_default(),
        }
    }

    /// The byte limit for the data after the JSON across all chunks.
    pub(crate) fn blob_cap(&self) -> u64 {
        self.max_blobs.all
    }

    /// The length of the data after the JSON. A compressed file is unpacked to its end, where its
    /// checksum is, without keeping the data. Errors: the compressed data is damaged, or there is
    /// more of it than the entries may have together.
    pub(crate) fn data_len(self) -> Result<u64, FormatError> {
        Ok(match self.tail {
            Tail::Slice { bytes, .. } => bytes.len() as u64,
            Tail::Whole(at) => match &self.json {
                Json::Whole { buf, .. } => buf.len().saturating_sub(at) as u64,
                _ => 0,
            },
            Tail::Parts { file, at } => file.len().saturating_sub(at),
            Tail::Stream { read, rest, .. } => {
                let most = self.max_blobs.all;
                let mut data = io::Cursor::new(read).chain(rest).take(most.saturating_add(1));
                let len = io::copy(&mut data, &mut io::sink()).map_err(damaged)?;
                if len > most {
                    return Err(FormatError::TooBig);
                }
                len
            }
            Tail::None => 0,
        })
    }

    /// The entries `[offset, length]` of the data after the JSON → each one's bytes, `None` for
    /// one that isn't there (the data ends before it). Entries naming the same bytes (only in
    /// hand-made files) share one buffer. Errors: the compressed data is damaged, or the entries
    /// of a compressed file are larger than [`MAX_BLOB`] each or the caps' `blobs` together (for each
    /// chunk of an uncapped file, past the first as far as the free memory has room), or
    /// an uncompressed file's tail is larger than an explicit tail limit, or the
    /// distinct entries found larger together than the data they are in (overlapping entries
    /// would copy the same bytes once each, #3574). Entries are read in the order of their
    /// offsets, each straight into its own buffer. A capped file ([`Self::within_capped`]) takes
    /// its own totals in place of [`MAX_BLOBS`] and [`MAX_WORK`].
    pub(crate) fn entries(self, wanted: &[[u64; 2]]) -> Result<Vec<Entry>, FormatError> {
        let work = self.max_work;
        self.entries_within(wanted, work)
    }

    /// Read the entries within the work limit. Count encoded input on each restart.
    fn entries_within(self, wanted: &[[u64; 2]], work: u64) -> Result<Vec<Entry>, FormatError> {
        let (max_blob, max_blobs, capped) = (self.max_blob, self.max_blobs, self.capped);
        // Entries of an uncompressed file are bounded by the bytes it has.
        let any = Most::of(u64::MAX);
        let mut out: Vec<Entry> = vec![None; wanted.len()];
        // Data in memory is read through the crate's `Entries`: entries naming the same bytes
        // share them, and the bytes copied stay within the data.
        let in_memory = |tail: &[u8], out: &mut Vec<Entry>| {
            let mut entries = Entries::new(tail);
            for (slot, &w) in out.iter_mut().zip(wanted) {
                *slot = entries.blob(w).map_err(|e| match e {
                    craft_vectorcraft_format::Error::TooBig => FormatError::TooBig,
                    e => e.into(),
                })?;
            }
            Ok::<(), FormatError>(())
        };
        match self.tail {
            Tail::Slice { bytes, limit } => {
                let tail_len = bytes.len() as u64;
                if limit.is_some_and(|limit| tail_len > limit) {
                    return Err(FormatError::TooBig);
                }
                within(wanted, any, Most::of(limit.unwrap_or_else(|| max_blobs.first.max(tail_len))))?;
                in_memory(bytes, &mut out)?;
            }
            Tail::Whole(at) => {
                within(wanted, max_blob, max_blobs)?;
                let buf = match &self.json {
                    Json::Whole { buf, .. } => buf.as_slice(),
                    _ => &[],
                };
                in_memory(buf.get(at..).unwrap_or_default(), &mut out)?;
            }
            Tail::None => in_memory(&[], &mut out)?,
            // Read by the rules of an uncompressed file in memory.
            Tail::Parts { file, at } => {
                let tail_len = file.len().saturating_sub(at);
                within(wanted, any, Most::of(max_blobs.first.max(tail_len)))?;
                drop(self.json);
                let mut done: HashMap<[u64; 2], Entry> = HashMap::new();
                let mut copied = 0u64;
                for (slot, &w) in out.iter_mut().zip(wanted) {
                    if let Some(e) = done.get(&w) {
                        *slot = e.clone();
                        continue;
                    }
                    let [offset, len] = w;
                    // Counted before it is read, so that overlapping entries don't fill the memory.
                    if offset.checked_add(len).is_some_and(|end| end <= tail_len) {
                        copied = copied.saturating_add(len);
                        if copied > tail_len {
                            return Err(FormatError::TooBig);
                        }
                    }
                    *slot = at.checked_add(offset).map(|from| file.read_at(from, len)).transpose()?.flatten().map(Arc::new);
                    done.insert(w, slot.clone());
                }
            }
            Tail::Stream { file, at, read, rest } => {
                drop(self.json);
                within(wanted, max_blob, max_blobs)?;
                // The entries read so far, by `[offset, length]`, and the bytes copied for them.
                let mut done: HashMap<[u64; 2], Entry> = HashMap::new();
                let mut copied = 0u64;
                let mut order: Vec<usize> = (0..wanted.len()).collect();
                order.sort_by_key(|&i| wanted.get(i).map_or(0, |w| w[0]));
                let mut s = Stream { r: Box::new(io::Cursor::new(read).chain(rest)), replay: None, pos: 0, file, at, left: work };
                // How far into the data the stream has been: the bytes copied stay within it.
                let mut seen = 0u64;
                for i in order {
                    let Some(&w) = wanted.get(i) else { continue };
                    let Some(slot) = out.get_mut(i) else { continue };
                    if let Some(e) = done.get(&w) {
                        *slot = e.clone();
                        continue;
                    }
                    *slot = s.entry(w[0], w[1])?.map(Arc::new);
                    copied = copied.saturating_add(slot.as_ref().map_or(0, |e| e.len() as u64));
                    seen = seen.max(s.pos);
                    if copied > seen {
                        return Err(FormatError::TooBig);
                    }
                    done.insert(w, slot.clone());
                }
                let remaining = if capped { max_blobs.all.checked_sub(s.pos).ok_or(FormatError::TooBig)? } else { max_blobs.all };
                s.finish(remaining, capped)?;
            }
        }
        Ok(out)
    }
}

/// Reads `r` in steps of up to `chunk` bytes through the marker after the first NUL, or to the end.
/// Reports the bytes read and whether they contain a NUL. The first chunk's JSON and the marker
/// are read without checking free memory. Returns `Err(None)` if scanning exceeds the size bound,
/// or [`SourceError::Memory`] if a read past the first chunk and marker needs more memory.
fn up_to_marker(r: &mut impl Read, chunk: u64, max: Most) -> Result<(Vec<u8>, bool), Option<io::Error>> {
    // Leave room to read a marker whose NUL comes after its first byte.
    let lookahead = 2 * BLOB_MAGIC.len() as u64;
    let room = Most { first: max.first.saturating_add(lookahead), all: max.all.saturating_add(lookahead) };
    let mut buf = Vec::new();
    let mut nul = None;
    let mut searched = 0;
    loop {
        let step = room.make_room(r, &mut buf, chunk)?;
        let n = r.by_ref().take(step).read_to_end(&mut buf)?;
        if nul.is_none() {
            nul = buf.get(searched..).and_then(|b| memchr::memchr(0, b)).map(|p| p + searched);
            searched = buf.len();
        }
        if n == 0 || nul.is_some_and(|z| buf.len() >= z + BLOB_MAGIC.len()) {
            return Ok((buf, nul.is_some()));
        }
        if buf.len() as u64 > max.all.saturating_add(chunk) {
            return Err(None);
        }
    }
}

/// Reads the rest of `r` after what `buf` has of it, which may be `max` bytes in all.
fn read_whole(r: &mut impl Read, buf: &mut Vec<u8>, max: Most) -> Result<(), FormatError> {
    if buf.len() as u64 > max.all {
        return Err(FormatError::TooBig);
    }
    loop {
        let step = max.make_room(r, buf, DISK_CHUNK).map_err(damaged)?;
        let left = max.all.saturating_add(1).saturating_sub(buf.len() as u64);
        let n = r.by_ref().take(left.min(step)).read_to_end(buf).map_err(damaged)?;
        if buf.len() as u64 > max.all {
            return Err(FormatError::TooBig);
        }
        if n == 0 {
            return Ok(());
        }
    }
}

/// Are the entries at most `each` bytes long each and `all` together? Checked before any is read. Those
/// past the first chunk need free memory for all of them.
fn within(wanted: &[[u64; 2]], each: Most, all: Most) -> Result<(), FormatError> {
    let mut total = 0u64;
    let mut longest = 0u64;
    for &[_, len] in wanted {
        longest = longest.max(len);
        total = total.saturating_add(len);
    }
    if longest > each.all || total > all.all {
        return Err(FormatError::TooBig);
    }
    if longest > each.first || total > all.first {
        need_memory(total)?;
    }
    Ok(())
}

/// The compressed file read again from its start, within a limit on the encoded bytes.
struct ReplayInput<'a> {
    reader: BufReader<io::Take<SourceReader<'a>>>,
    /// Encoded bytes from the current decoder position to the end of the source.
    remaining: u64,
    /// Encoded bytes the decoder may consume in this operation.
    left: u64,
}

impl BufRead for ReplayInput<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.remaining == 0 {
            return Ok(&[]);
        }
        if self.left == 0 {
            return Err(io::Error::other(FormatError::TooBig));
        }
        // Limit the source read as well as the bytes visible from an earlier fill.
        let limit = self.left.min(self.remaining);
        self.reader.get_mut().set_limit(limit);
        let buf = self.reader.fill_buf()?;
        let len = buf.len().min(usize::try_from(limit).unwrap_or(usize::MAX));
        Ok(&buf[..len])
    }

    fn consume(&mut self, n: usize) {
        self.reader.consume(n);
        self.left -= n as u64;
        self.remaining -= n as u64;
    }
}

impl Read for ReplayInput<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let n = self.fill_buf()?.read(out)?;
        self.consume(n);
        Ok(n)
    }
}

/// The data after a compressed file's JSON, being unpacked.
struct Stream<'a> {
    r: Box<dyn Read + 'a>,
    /// The active reader in place of `r` once an entry has started the stream over.
    replay: Option<flate2::bufread::GzDecoder<ReplayInput<'a>>>,
    /// Position of the active reader in the data after the JSON.
    pos: u64,
    file: Source<'a>,
    /// Where the data after the JSON starts in the unpacked stream.
    at: u64,
    /// Remaining work budget for entries, gaps before them, and any restart from the beginning.
    /// The default is [`MAX_WORK`] per chunk. A capped preview budgets only the tail, since it reads one
    /// entry in order. [`Unpacked::within_capped`] also budgets for replaying the JSON.
    left: u64,
}

/// Work per chunk for entries, gaps, and replay of the JSON and marker.
/// The entries' lengths alone don't bound it: one byte asked for at a far offset unpacks all
/// that lies before it, and each entry behind the last one starts the stream over (#1699).
const MAX_WORK: u64 = MAX_BLOBS + MAX_JSON;

impl Stream<'_> {
    /// Count `n` bytes against the budget.
    fn spend(&mut self, n: u64) -> Result<(), FormatError> {
        self.left = self.left.checked_sub(n).ok_or(FormatError::TooBig)?;
        Ok(())
    }

    /// Let `read` unpack up to `n` bytes → how many there were. Counts them against the budget or,
    /// after a restart, the encoded bytes they took when those are more.
    fn read_with(&mut self, n: u64, read: impl FnOnce(&mut dyn Read) -> io::Result<u64>) -> Result<u64, FormatError> {
        let cap = n.min(self.left.saturating_add(1));
        let (got, encoded) = match &mut self.replay {
            Some(dec) => {
                let got = read(&mut (&mut *dec).take(cap)).map_err(damaged)?;
                // The first delta includes the gzip header read by the constructor.
                (got, self.left - dec.get_ref().left)
            }
            None => (read(&mut (&mut self.r).take(cap)).map_err(damaged)?, 0),
        };
        self.spend(got.max(encoded))?;
        if let Some(dec) = &mut self.replay {
            dec.get_mut().left = self.left;
        }
        Ok(got)
    }

    /// Unpack and drop up to `n` bytes → how many there were.
    fn skip(&mut self, n: u64) -> Result<u64, FormatError> {
        let skipped = self.read_with(n, |r| io::copy(r, &mut io::sink()))?;
        self.pos = self.pos.checked_add(skipped).ok_or(FormatError::TooBig)?;
        Ok(skipped)
    }

    /// Start the stream over and unpack to `offset` in the data after the JSON → whether the data
    /// goes that far. Only entries out of order or overlapping (hand-made files) need it.
    fn restart(&mut self, offset: u64) -> Result<bool, FormatError> {
        let prefix = self.at.checked_add(offset).ok_or(FormatError::TooBig)?;
        if let Some(old) = self.replay.take() {
            // These bytes came from the source but the decoder did not consume them.
            self.spend(old.get_ref().reader.buffer().len() as u64)?;
        }
        self.r = Box::new(io::empty());
        // Use a fixed buffer size because discarded input counts against the work limit.
        let reader = BufReader::with_capacity(8 << 10, self.file.reader(0).take(self.left));
        let input = ReplayInput { reader, remaining: self.file.len(), left: self.left };
        self.replay = Some(flate2::bufread::GzDecoder::new(input));
        let skipped = self.read_with(prefix, |r| io::copy(r, &mut io::sink()))?;
        self.pos = skipped.saturating_sub(self.at);
        Ok(skipped == prefix)
    }

    /// Unpack up to `remaining` more bytes. A capped file's data must end within them, and its
    /// checksum is verified. An uncapped file's is when its data ends before `remaining` bytes.
    fn finish(mut self, remaining: u64, capped: bool) -> Result<(), FormatError> {
        let r: &mut dyn Read = match &mut self.replay {
            Some(dec) => {
                // The final pass runs once and cannot restart, so the file's length bounds it. Allow
                // all remaining encoded bytes, including the footer.
                let input = dec.get_mut();
                input.left = input.remaining;
                dec
            }
            None => self.r.as_mut(),
        };
        let drained = io::copy(&mut (&mut *r).take(remaining), &mut io::sink()).map_err(damaged)?;
        // Only a capped reader must reject one more byte of unrequested output.
        if capped && drained == remaining && io::copy(&mut r.take(1), &mut io::sink()).map_err(damaged)? != 0 {
            return Err(FormatError::TooBig);
        }
        Ok(())
    }

    /// The entry at `offset`, `len` bytes long (`None`: the data ends before it does).
    fn entry(&mut self, offset: u64, len: u64) -> Result<Option<Vec<u8>>, FormatError> {
        if offset < self.pos && !self.restart(offset)? {
            return Ok(None);
        }
        let gap = offset - self.pos;
        if self.skip(gap)? < gap {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        let n = usize::try_from(len).map_err(|_| FormatError::TooBig)?;
        let most = n.min(usize::try_from(self.left.saturating_add(1)).unwrap_or(usize::MAX));
        let first = most.min(RESERVE_MAX);
        bytes.try_reserve_exact(first).map_err(|_| SourceError::Memory)?;
        let got = self.read_with(most as u64, |r| {
            let mut got = (&mut *r).take(first as u64).read_to_end(&mut bytes)?;
            while (RESERVE_MAX..most).contains(&got) {
                let more = got.min(most - got);
                bytes.try_reserve_exact(more).map_err(|_| io::Error::other(SourceError::Memory))?;
                let read = (&mut *r).take(more as u64).read_to_end(&mut bytes)?;
                got += read;
                if read < more {
                    break;
                }
            }
            Ok(got as u64)
        })?;
        self.pos = self.pos.checked_add(got).ok_or(FormatError::TooBig)?;
        Ok((got == len).then_some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;
    use crate::MAX_JSON;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(bytes).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn a_capped_read_limits_unpacked_bytes_without_a_valid_marker() {
        let mut decoded = b"{\0".to_vec();
        decoded.resize(4096, b' ');
        let file = gzip(&decoded);
        let caps = ReadCaps { json: 128, blobs: 8192 };
        assert!(matches!(Unpacked::open(&file, caps), Err(FormatError::TooBig)));
    }

    /// #1699: reading a streamed file's entries unpacks a bounded number of bytes, whatever
    /// their offsets: a far offset and entries behind one another are refused past the budget.
    #[test]
    fn a_streamed_files_entries_are_found_within_a_work_budget() {
        let tail: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
        let mut file = b"{}".to_vec();
        file.extend(crate::BLOB_MAGIC);
        file.extend(&tail);
        let file = gzip(&file);
        let read = |wanted: &[[u64; 2]], work: u64| {
            let u = Unpacked::new(&file).unwrap();
            assert!(matches!(u.tail, Tail::Stream { .. }), "read as a stream");
            u.entries_within(wanted, work)
        };
        // Entries one after the other: the tail is unpacked once.
        let parts = read(&[[0, 1000], [1000, 3096]], 4096).unwrap();
        assert_eq!(parts, vec![Some(Arc::new(tail[..1000].to_vec())), Some(Arc::new(tail[1000..].to_vec()))]);
        // One byte at the far end is the whole tail's work.
        assert_eq!(read(&[[4095, 1]], 4096).unwrap(), vec![Some(Arc::new(vec![tail[4095]]))]);
        assert!(matches!(read(&[[4095, 1]], 4000), Err(FormatError::TooBig)));
        // Entries over the same bytes start the stream again each time: counted, then refused.
        let same: Vec<[u64; 2]> = (0..50).map(|i| [4000, 1 + i]).collect();
        assert!(read(&same, 50 * (4096 + 64)).is_ok());
        assert!(matches!(read(&same, 3 * 4096), Err(FormatError::TooBig)));
        // An offset past the data is still just missing, and the default budget reads all of it.
        assert_eq!(read(&[[1 << 40, 1]], 1 << 20).unwrap(), vec![None]);
        assert_eq!(Unpacked::new(&file).unwrap().entries(&[[0, 4096]]).unwrap(), vec![Some(Arc::new(tail.clone()))]);
        // A capped file finds its entries within its own caps: a small entry far into the data,
        // entries larger than the cap together, or data that goes on past the cap after the
        // entries, are refused.
        let capped = |cap: u64| Unpacked::within_capped(&file, 64, MAX_UNPACKED, cap).unwrap();
        assert_eq!(capped(4096).entries(&[[0, 16]]).unwrap(), vec![Some(Arc::new(tail[..16].to_vec()))]);
        assert!(matches!(capped(4095).entries(&[[0, 16]]), Err(FormatError::TooBig)));
        assert!(matches!(capped(4095).entries(&[[4095, 1]]), Err(FormatError::TooBig)));
        assert!(matches!(capped(16).entries(&[[4000, 1]]), Err(FormatError::TooBig)));
        assert!(matches!(capped(16).entries(&[[0, 17]]), Err(FormatError::TooBig)));
        assert_eq!(Unpacked::new(&file).unwrap().entries(&[[4000, 1]]).unwrap(), vec![Some(Arc::new(vec![tail[4000]]))]);
    }

    /// After a restart, a capped file's data still ends within the cap and its checksum is still
    /// verified. The data is longer than the first [`CHUNK`], so opening the file does not reach
    /// its end.
    #[test]
    fn a_restarted_stream_is_checked_to_its_end() {
        let n = 2 * CHUNK;
        let mut body = b"{}".to_vec();
        body.extend(crate::BLOB_MAGIC);
        body.resize(body.len() + n as usize, 7);
        let read = |file: &[u8]| {
            let u = Unpacked::within_capped(file, 4096, MAX_UNPACKED, n).unwrap();
            assert!(matches!(u.tail, Tail::Stream { .. }), "read as a stream");
            u.entries(&[[1, 2], [2, 1], [n - 1, 1]])
        };
        let mut file = gzip(&body);
        assert_eq!(read(&file).unwrap(), vec![Some(Arc::new(vec![7, 7])), Some(Arc::new(vec![7])), Some(Arc::new(vec![7]))]);
        let checksum = file.len() - 8;
        // The file ends within its footer.
        assert!(matches!(read(&file[..checksum + 4]), Err(FormatError::NotVectorcraft(_))));
        file[checksum] ^= 1;
        assert!(matches!(read(&file), Err(FormatError::NotVectorcraft(_))));
        body.push(7);
        assert!(matches!(read(&gzip(&body)), Err(FormatError::TooBig)));
    }

    /// A compressed file on disk, longer than the bytes held from its start, gives an entry inside
    /// the one before it, and the compressed bytes read again count against the work budget.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn an_entry_on_disk_reads_back_after_a_restart() {
        use vectorcraft_doc::source::{HEAD, OpenFile};
        // 200,000 bytes that unpack to nothing come before the data.
        let file = after_empty_blocks(40_000, &[&b"{}"[..], crate::BLOB_MAGIC, &[0, 7, 8]].concat());
        assert!(file.len() > 2 * HEAD);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.vectorcraft");
        std::fs::write(&path, &file).unwrap();
        let open = OpenFile::open(&path).unwrap();
        let read = |work| Unpacked::of(Source::File(&open)).unwrap().entries_within(&[[1, 2], [2, 1]], work);
        assert_eq!(read(MAX_WORK).unwrap(), vec![Some(Arc::new(vec![7, 8])), Some(Arc::new(vec![8]))]);
        assert!(matches!(read(100_000), Err(FormatError::TooBig)));
        assert!(!open.is_held_whole());
    }

    /// A restart counts the bytes that were read from the file and not unpacked. Here they come
    /// after the end of the compressed data.
    #[test]
    fn a_restart_counts_the_input_left_in_its_buffer() {
        let mut file = gzip(&[1, 2]);
        file.resize(file.len() + 4000, 0);
        let mut stream = Stream { r: Box::new(io::empty()), replay: None, pos: 3, file: Source::Borrowed(&file), at: 0, left: 3000 };
        assert_eq!(stream.entry(0, 2).unwrap(), Some(vec![1, 2]));
        assert!(matches!(stream.entry(0, 2), Err(FormatError::TooBig)));
    }

    /// A gzip header without a name.
    const GZIP_HEAD: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];

    /// `data` as one deflate block that is not compressed.
    fn stored_block(data: &[u8], last: bool) -> Vec<u8> {
        let n = u16::try_from(data.len()).unwrap();
        let mut block = vec![u8::from(last), n as u8, (n >> 8) as u8, !n as u8, (!n >> 8) as u8];
        block.extend(data);
        block
    }

    /// A compressed file of `body` with `blocks` blocks of no data before it, 5 bytes each.
    fn after_empty_blocks(blocks: usize, body: &[u8]) -> Vec<u8> {
        let mut file = GZIP_HEAD.to_vec();
        for _ in 0..blocks {
            file.extend(stored_block(&[], false));
        }
        file.extend(stored_block(body, true));
        let mut crc = flate2::Crc::new();
        crc.update(body);
        file.extend(crc.sum().to_le_bytes());
        file.extend((body.len() as u32).to_le_bytes());
        file
    }

    /// Entries that start the stream again each read the compressed bytes before them again, which
    /// count against the work budget though they unpack to little: a prefix of empty stored blocks
    /// costs its compressed length on every restart.
    #[test]
    fn restarting_the_stream_is_charged_for_the_compressed_bytes_it_reads() {
        // 20,000 bytes that unpack to nothing come before the data.
        let file = after_empty_blocks(4000, &[&b"{}"[..], crate::BLOB_MAGIC, &[0, 7, 8]].concat());
        let read = |wanted: &[[u64; 2]], work: u64| {
            let u = Unpacked::new(&file).unwrap();
            assert!(matches!(u.tail, Tail::Stream { .. }), "read as a stream");
            u.entries_within(wanted, work)
        };
        // An entry inside the one before it starts the stream over.
        // Leave a one-byte gap so the three bytes copied fit within the three bytes visited.
        let wanted = [[1, 2], [2, 1]];
        assert_eq!(read(&wanted, 1 << 20).unwrap(), vec![Some(Arc::new(vec![7, 8])), Some(Arc::new(vec![8]))]);
        assert!(matches!(read(&wanted, 8000), Err(FormatError::TooBig)));

        // Empty blocks after the first replayed byte also count, whether in a gap or an entry.
        let mut after = GZIP_HEAD.to_vec();
        after.extend(stored_block(&[1], false));
        for _ in 0..4000 {
            after.extend(stored_block(&[], false));
        }
        after.extend(stored_block(&[2], true));
        for gap in [0, 1] {
            let mut stream = Stream { r: Box::new(io::empty()), replay: None, pos: 3, file: Source::Borrowed(&after), at: 0, left: 8000 };
            assert_eq!(stream.entry(0, 1).unwrap(), Some(vec![1]));
            assert!(matches!(stream.entry(1 + gap, 1), Err(FormatError::TooBig)));
        }
    }

    /// #3587: a compressed file's JSON is capped wherever the cap runs, so a small gzip that
    /// unpacks past it is refused instead of being deserialized into a document several times
    /// its size.
    #[test]
    fn a_documents_json_is_capped() {
        // The cap itself: a quarter of the address space on wasm32, 1 GiB elsewhere.
        assert_eq!(MAX_JSON, if cfg!(target_arch = "wasm32") { 256 << 20 } else { 1 << 30 });
        let mut json = br#"{"format":"vectorcraft","pad":""#.to_vec();
        json.extend(std::iter::repeat_n(b'x', 4096));
        json.extend(br#""}"#);
        let gz = gzip(&json);
        // Within the target's cap the file opens, and the JSON reads back whole.
        assert!(Unpacked::new(&gz).is_ok());
        assert_eq!(Unpacked::within(&gz, json.len() as u64).unwrap().json(), json.as_slice());
        // One byte past the cap, the whole document is refused with TooBig.
        assert!(matches!(Unpacked::within(&gz, json.len() as u64 - 1), Err(FormatError::TooBig)));
    }

    /// A compressed file with data after its JSON is refused past its budget on both paths: the
    /// JSON before the marker where the writer puts it, and the whole file when the marker is
    /// elsewhere and the file is unpacked whole.
    #[test]
    fn a_compressed_file_with_data_is_capped_on_both_paths() {
        let with_data = |json: &[u8]| {
            let mut file = json.to_vec();
            file.extend(crate::BLOB_MAGIC);
            file.extend([1u8; 64]);
            file
        };
        let mut json = br#"{"pad":""#.to_vec();
        json.extend(std::iter::repeat_n(b'x', 4096));
        json.extend(br#""}"#);
        let streamed = gzip(&with_data(&json));
        let max_json = json.len() as u64;
        let opened = Unpacked::within(&streamed, max_json).unwrap();
        assert!(matches!(opened.tail, Tail::Stream { .. }), "read as a stream");
        assert_eq!(opened.json(), json.as_slice());
        assert!(matches!(Unpacked::within(&streamed, max_json - 1), Err(FormatError::TooBig)));
        // No `}` before the marker: unpacked whole, within the whole-file cap and not one byte past it.
        let plain = with_data(b"1");
        let whole = gzip(&plain);
        let max_whole = plain.len() as u64;
        let opened = Unpacked::within_capped(&whole, 64, max_whole, MAX_BLOBS).unwrap();
        assert!(matches!(opened.tail, Tail::Whole(_)), "unpacked whole");
        assert_eq!(opened.json(), b"1");
        assert!(matches!(Unpacked::within_capped(&whole, 64, max_whole - 1, MAX_BLOBS), Err(FormatError::TooBig)));
    }

    #[test]
    fn entries_sharing_bytes_obey_the_limits_in_memory_too() {
        // Each entry within MAX_BLOB, together past MAX_BLOBS: many references to the same bytes.
        let many = vec![[0, MAX_BLOB]; 5];
        // Uncompressed.
        assert!(matches!(Unpacked::new(b"{}").unwrap().entries(&many), Err(FormatError::TooBig)));
        // Compressed, unpacked whole (no marker right after the JSON).
        let whole = gzip(b"{}\0x");
        assert!(matches!(Unpacked::new(&whole).unwrap().entries(&many), Err(FormatError::TooBig)));
        assert!(matches!(Unpacked::new(&whole).unwrap().entries(&[[0, MAX_BLOB + 1]]), Err(FormatError::TooBig)));
        // Uncompressed files keep no per-entry limit: a length the data doesn't have is just missing.
        assert_eq!(Unpacked::new(b"{}").unwrap().entries(&[[0, MAX_BLOB + 1]]).unwrap(), vec![None]);
        // Within the limits, entries naming the same bytes share them.
        let file = b"{}\n\0VCBLOBS\0abcd";
        let shared = Unpacked::new(file).unwrap().entries(&[[0, 4], [0, 4]]).unwrap();
        assert_eq!(shared, vec![Some(Arc::new(b"abcd".to_vec())), Some(Arc::new(b"abcd".to_vec()))]);
        assert!(Arc::ptr_eq(shared[0].as_ref().unwrap(), shared[1].as_ref().unwrap()));
    }

    /// Each chunk of a compressed file may unpack to the limits. A file that unpacks to more than one
    /// chunk's needs the memory for it, and one past the limits of all its chunks is refused.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn each_chunk_of_a_compressed_file_may_unpack_to_the_limits() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
        let n = 2 << 20;
        let json = [&br#"{"pad":""#[..], &vec![b'x'; n], br#""}"#].concat();
        let tail: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
        let third = json.len().max(tail.len()).div_ceil(3) as u64;
        let limits = Limits { json: third, whole: 2 * third, blob: third, blobs: third, chunk: u64::MAX };
        let with_tail = |json: &[u8]| [json, crate::BLOB_MAGIC, &tail].concat();
        // The JSON, the data after it as it is streamed, and a file unpacked whole.
        let entry: &[[u64; 2]] = &[[0, n as u64]];
        let files = [("json", gzip(&json), &entry[..0]), ("entries", gzip(&with_tail(b"{}")), entry), ("whole", gzip(&with_tail(b"1")), entry)];
        for (what, gz, wanted) in &files {
            let len = gz.len() as u64;
            let read = |chunk, free| {
                with_free(Some(free), None, || Unpacked::of_within(Source::Borrowed(gz), Limits { chunk, ..limits }).and_then(|f| f.entries(wanted)))
            };
            let room = SPARE_MEMORY + (64 << 20);
            let expected: Vec<Entry> = wanted.iter().map(|_| Some(Arc::new(tail.clone()))).collect();
            assert_eq!(read(len.div_ceil(3), room).unwrap(), expected, "{what}: three chunks");
            assert!(matches!(read(len, room), Err(FormatError::TooBig)), "{what}: one chunk");
            assert!(matches!(read(len.div_ceil(3), SPARE_MEMORY), Err(FormatError::Source(SourceError::Memory))), "{what}: no memory");
        }

        let mut boundary = json[..third as usize - 2].to_vec();
        boundary.extend_from_slice(br#""}"#);
        let read = |data: &[u8], wanted: &[[u64; 2]]| {
            let gz = gzip(data);
            let chunk = (gz.len() as u64).div_ceil(3);
            assert_eq!(Chunks::of(gz.len() as u64, chunk).count(1), 3);
            with_free(Some(0), None, || {
                let file = Unpacked::of_within(Source::Borrowed(&gz), Limits { chunk, ..limits })?;
                let json = file.json().to_vec();
                Ok((json, file.entries(wanted)?))
            })
        };
        assert_eq!(read(&boundary, &[]).unwrap().0, boundary);
        let entry = b"entry";
        let marked = [boundary.as_slice(), BLOB_MAGIC, entry].concat();
        assert_eq!(read(&marked, &[[0, entry.len() as u64]]).unwrap(), (boundary.clone(), vec![Some(Arc::new(entry.to_vec()))]));
        boundary.resize(boundary.len() + 2 * BLOB_MAGIC.len(), b' ');
        assert_eq!(read(&boundary, &[]).unwrap().0, boundary);
        boundary.push(b' ');
        assert!(matches!(read(&boundary, &[]), Err(FormatError::Source(SourceError::Memory))));

        let read = |len| {
            let mut buf = vec![b'x'; 1];
            let mut rest = &tail[..len];
            with_free(Some(0), None, || read_whole(&mut rest, &mut buf, Most { first: 128, all: 384 })).map(|()| buf.len())
        };
        assert_eq!(read(127).unwrap(), 128);
        assert!(matches!(read(128), Err(FormatError::Source(SourceError::Memory))));
    }

    /// A file on disk is read by the rules of the same bytes in memory, whichever way its JSON ends,
    /// and only a marker away from where the writer puts it takes the whole file. The data after the
    /// JSON has the same length either way: none where the marker does not follow the JSON.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_file_on_disk_reads_as_the_same_bytes_in_memory() {
        use vectorcraft_doc::source::OpenFile;
        let dir = tempfile::tempdir().unwrap();
        // Past the first bytes that tell the format.
        let tail: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let with = |json: &[u8]| [json, crate::BLOB_MAGIC, &tail].concat();
        let n = tail.len() as u64;
        let (plain, odd, number) = (with(b"{}"), with(b"{}\n"), with(b"1"));
        let files = [
            ("uncompressed", plain.clone(), false, n),
            ("a line break before the marker", odd.clone(), true, 0),
            ("a number before the marker", number.clone(), true, n),
            ("no data", b"{\"a\": 1}".to_vec(), false, 0),
            ("compressed", gzip(&plain), false, n),
            ("compressed, a line break before the marker", gzip(&odd), false, 0),
            ("compressed, a number before the marker", gzip(&number), false, n),
            ("compressed, no data", gzip(b"{}"), false, 0),
        ];
        let wanted: [&[[u64; 2]]; 6] =
            [&[[90_000, 10_000], [0, 9]], &[[5, 5], [5, 5]], &[[n, 1], [u64::MAX, 2], [0, n + 1]], &[[n, 0]], &[[0, n], [1, n - 1]], &[]];
        for (what, bytes, whole, length) in &files {
            let path = dir.path().join("art.vectorcraft");
            std::fs::write(&path, bytes).unwrap();
            for wanted in wanted {
                let open = OpenFile::open(&path).unwrap();
                let file = Unpacked::of(Source::File(&open)).unwrap();
                let memory = Unpacked::of(Source::Borrowed(bytes)).unwrap();
                assert_eq!(file.json(), memory.json(), "{what}");
                let (read, same) = (file.entries(wanted), memory.entries(wanted));
                assert_eq!(read.map_err(|e| e.to_string()), same.map_err(|e| e.to_string()), "{what}: {wanted:?}");
                assert_eq!(open.is_held_whole(), *whole, "{what}");
            }
            let open = OpenFile::open(&path).unwrap();
            for source in [Source::File(&open), Source::Borrowed(bytes)] {
                assert_eq!(Unpacked::of(source).unwrap().data_len().unwrap(), *length, "{what}");
            }
        }
        // Entries naming the same bytes share them.
        std::fs::write(dir.path().join("shared"), &plain).unwrap();
        let open = OpenFile::open(&dir.path().join("shared")).unwrap();
        let shared = Unpacked::of(Source::File(&open)).unwrap().entries(&[[0, 4], [0, 4]]).unwrap();
        assert!(Arc::ptr_eq(shared[0].as_ref().unwrap(), shared[1].as_ref().unwrap()));
    }

    /// The bytes held for `entries`, each buffer counted once however many entries share it.
    macro_rules! stored {
        ($entries:expr) => {{
            let mut bufs = std::collections::HashSet::new();
            $entries.iter().flatten().filter(|e| bufs.insert(e.as_ptr())).map(|e| e.len()).sum::<usize>()
        }};
    }

    /// #3574: entries naming the same bytes, or overlapping ones, would copy them once each, far
    /// past the data the file has: they share one buffer or are refused, in memory and streamed.
    #[test]
    fn entries_sharing_bytes_hold_no_more_than_the_data() {
        let tail: Vec<u8> = (0..65536u32).map(|i| (i % 251) as u8).collect();
        let n = tail.len() as u64;
        let same = vec![[0, n]; 50];
        let overlapping: Vec<[u64; 2]> = (0..50).map(|i| [i, n - i]).collect();
        let with = |json: &[u8]| {
            let mut file = json.to_vec();
            file.extend(crate::BLOB_MAGIC);
            file.extend(&tail);
            file
        };
        let plain = with(b"{}");
        // Compressed, unpacked whole (the marker isn't right after a `}`), and streamed.
        let whole = gzip(&with(b"1"));
        let streamed = gzip(&plain);
        for file in [&plain, &whole, &streamed] {
            let u = Unpacked::new(file).unwrap();
            let kind = match u.tail {
                Tail::Slice { .. } => "in place",
                Tail::Whole(_) => "whole",
                Tail::Stream { .. } => "streamed",
                Tail::Parts { .. } => "in parts",
                Tail::None => "no data",
            };
            match u.entries(&same) {
                Ok(e) => {
                    assert_eq!(e.len(), same.len(), "{kind}: one result per requested entry");
                    assert!(stored!(e) <= tail.len(), "{kind}: {} bytes held for {} of data", stored!(e), tail.len());
                    assert!(e.iter().all(|e| e.as_deref().map(|b| &b[..]) == Some(&tail[..])), "{kind}");
                }
                Err(e) => assert!(matches!(e, FormatError::TooBig), "{kind}: {e}"),
            }
            match Unpacked::new(file).unwrap().entries(&overlapping) {
                Ok(e) => assert!(stored!(e) <= tail.len(), "{kind}: {} bytes held for {} of data", stored!(e), tail.len()),
                Err(e) => assert!(matches!(e, FormatError::TooBig), "{kind}: {e}"),
            }
            // One entry over all of it is fine.
            let one = Unpacked::new(file).unwrap().entries(&same[..1]).unwrap();
            assert_eq!(one[0].as_deref().map(|b| &b[..]), Some(&tail[..]), "{kind}");
        }
    }
}
