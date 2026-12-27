//! Reading a file: its JSON, then the entries of the data after it (v4) one by one. A compressed
//! file is unpacked as a stream: the JSON into one buffer, each entry straight into its own, so
//! the file is never held unpacked as a whole. An uncompressed file on disk is read the same way,
//! part by part, and not held as a whole either. Limits apply per part ([`crate::MAX_JSON`], [`MAX_BLOB`],
//! [`crate::MAX_BLOBS`], or the smaller [`ReadCaps`] a reader gives), guarding against decompression bombs.

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::Arc;

use craft_vectorcraft_format::{Entries, marker_at, split_tail};
use flate2::read::GzDecoder;
use vectorcraft_doc::source::{Source, SourceError, SourceReader};

use crate::{BLOB_MAGIC, FormatError, MAX_BLOB, MAX_BLOBS, MAX_JSON, MAX_UNPACKED, ReadCaps, is_compressed};

/// Bytes unpacked at a time while looking for the end of the JSON.
const CHUNK: u64 = 64 << 10;
/// Bytes of an uncompressed file on disk read at a time while looking for the end of the JSON.
const DISK_CHUNK: u64 = 1 << 20;
/// Most bytes reserved for an entry before any of it is unpacked.
const RESERVE_MAX: usize = 64 << 20;

/// The error of unpacking a file: that of reading it from the disk, else that its data is damaged.
fn damaged(e: io::Error) -> FormatError {
    match e.downcast::<SourceError>() {
        Ok(e) => e.into(),
        Err(e) => FormatError::NotVectorcraft(format!("damaged compressed data: {e}")),
    }
}

/// An entry's bytes (`None`: the data ends before it), shared by the entries naming them.
pub(crate) type Entry = Option<Arc<Vec<u8>>>;

/// A file opened for reading: its JSON, and where the data after it is.
pub(crate) struct Unpacked<'a> {
    json: Json<'a>,
    tail: Tail<'a>,
    /// Most bytes the entries after the JSON may have together ([`MAX_BLOBS`] unless capped).
    max_blobs: u64,
    /// Most bytes unpacked to find them in a streamed file ([`MAX_WORK`] unless capped).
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
        let (json, tail) = Self::split(Source::Borrowed(bytes), max_json, MAX_UNPACKED)?;
        Ok(Self { json, tail, max_blobs: MAX_BLOBS, max_work: max_json.saturating_add(MAX_BLOBS).min(MAX_WORK), capped: false })
    }

    /// Open `file` (compressed or not), in memory or on disk, within the default caps.
    pub(crate) fn of(file: Source<'a>) -> Result<Self, FormatError> {
        let (json, tail) = Self::split(file, MAX_JSON, MAX_UNPACKED)?;
        Ok(Self { json, tail, max_blobs: MAX_BLOBS, max_work: MAX_WORK, capped: false })
    }

    /// Open `bytes` (compressed or not) within `caps` (each at most its default): the JSON part
    /// unpacks to at most `caps.json` bytes, and the entries after it are read within
    /// `caps.blobs` ([`Self::entries`]). An uncompressed file's JSON is already in memory, so the
    /// default cap doesn't apply to it, but a tighter one does: the document read from it is
    /// several times its size.
    pub(crate) fn open(bytes: &'a [u8], caps: ReadCaps) -> Result<Self, FormatError> {
        let caps = caps.within_defaults();
        if !is_compressed(bytes) && caps.json < ReadCaps::default().json && split_tail(bytes).0.len() as u64 > caps.json {
            return Err(FormatError::TooBig);
        }
        let capped = caps != ReadCaps::default();
        // Without a recognized marker, the data may all be JSON. Its cap must hold even
        // when the blob budget is larger. Ordinary document loads keep their existing limit.
        let whole = if capped { MAX_UNPACKED.min(caps.json) } else { MAX_UNPACKED };
        let (json, mut tail) = Self::split(Source::Borrowed(bytes), caps.json, whole)?;
        if let Tail::Slice { limit, .. } = &mut tail {
            *limit = (caps.blobs < MAX_BLOBS).then_some(caps.blobs);
        }
        let work = if capped { caps.blobs } else { MAX_WORK };
        Ok(Self { json, tail, max_blobs: caps.blobs, max_work: work, capped })
    }

    /// Open bytes, with a compressed file that lacks the marker after its JSON (unpacked
    /// whole) capped at `max_whole` bytes instead of [`MAX_UNPACKED`], the entries after the JSON
    /// at `max_blobs` bytes together instead of [`MAX_BLOBS`], and the bytes unpacked to find them
    /// at `max_json` and `max_blobs` together instead of [`MAX_WORK`]. A streamed file whose data
    /// after the JSON unpacks to more than `max_blobs` bytes is refused when its entries are read.
    pub(crate) fn within_capped(bytes: &'a [u8], max_json: u64, max_whole: u64, max_blobs: u64) -> Result<Self, FormatError> {
        let (json, tail) = Self::split(Source::Borrowed(bytes), max_json, max_whole)?;
        Ok(Self { json, tail, max_blobs, max_work: max_json.saturating_add(max_blobs).min(MAX_WORK), capped: true })
    }

    /// The JSON of `file` and where the data after it is, within `max_json` and `max_whole` when it
    /// is compressed.
    fn split(file: Source<'a>, max_json: u64, max_whole: u64) -> Result<(Json<'a>, Tail<'a>), FormatError> {
        if !is_compressed(file.head()) {
            return if matches!(file, Source::File(_)) { Self::split_on_disk(file) } else { Ok(Self::split_in_memory(file)) };
        }
        let mut dec = GzDecoder::new(file.reader(0));
        let (mut buf, nul) = up_to_marker(&mut dec, CHUNK, max_json).map_err(|e| e.map_or(FormatError::TooBig, damaged))?;
        if !nul {
            // No NUL, so no marker: all of it is JSON.
            if buf.len() as u64 > max_json {
                return Err(FormatError::TooBig);
            }
            return Ok((Json::Owned(buf), Tail::None));
        }
        // The marker where the writer puts it, right after the JSON's last byte: what is unpacked
        // so far reaches past it.
        if let Some(end) = marker_at(&buf) {
            if end as u64 > max_json {
                return Err(FormatError::TooBig);
            }
            let read = buf.split_off(end + BLOB_MAGIC.len());
            buf.truncate(end);
            let at = (end + BLOB_MAGIC.len()) as u64;
            return Ok((Json::Owned(buf), Tail::Stream { file, at, read, rest: Box::new(dec) }));
        }
        // Anything else (hand-made or damaged files) is unpacked whole and split as an
        // uncompressed file is.
        dec.take(max_whole + 1 - (buf.len() as u64).min(max_whole)).read_to_end(&mut buf).map_err(damaged)?;
        if buf.len() as u64 > max_whole {
            return Err(FormatError::TooBig);
        }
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
        let read = up_to_marker(&mut file.reader(0), DISK_CHUNK, u64::MAX);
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

    /// The entries `[offset, length]` of the data after the JSON → each one's bytes, `None` for
    /// one that isn't there (the data ends before it). Entries naming the same bytes (only in
    /// hand-made files) share one buffer. Errors: the compressed data is damaged, or the entries
    /// of a compressed file are larger than [`MAX_BLOB`] each or the caps' `blobs` together, or
    /// an uncompressed file's tail is larger than an explicit tail limit, or the
    /// distinct entries found larger together than the data they are in (overlapping entries
    /// would copy the same bytes once each, #3574). Entries are read in the order of their
    /// offsets, each straight into its own buffer. A capped file ([`Self::within_capped`]) takes
    /// its own totals in place of [`MAX_BLOBS`] and [`MAX_WORK`].
    pub(crate) fn entries(self, wanted: &[[u64; 2]]) -> Result<Vec<Entry>, FormatError> {
        let work = self.max_work;
        self.entries_within(wanted, work)
    }

    /// [`Self::entries`], unpacking at most `work` bytes of a streamed file to find them.
    fn entries_within(self, wanted: &[[u64; 2]], work: u64) -> Result<Vec<Entry>, FormatError> {
        let (max_blobs, capped) = (self.max_blobs, self.capped);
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
                within(wanted, u64::MAX, limit.unwrap_or_else(|| max_blobs.max(tail_len)))?;
                in_memory(bytes, &mut out)?;
            }
            Tail::Whole(at) => {
                within(wanted, MAX_BLOB, max_blobs)?;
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
                within(wanted, u64::MAX, max_blobs.max(tail_len))?;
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
                within(wanted, MAX_BLOB, max_blobs)?;
                drop(self.json);
                // The entries read so far, by `[offset, length]`, and the bytes copied for them.
                let mut done: HashMap<[u64; 2], Entry> = HashMap::new();
                let mut copied = 0u64;
                let mut order: Vec<usize> = (0..wanted.len()).collect();
                order.sort_by_key(|&i| wanted.get(i).map_or(0, |w| w[0]));
                let mut s = Stream { r: Box::new(io::Cursor::new(read).chain(rest)), pos: 0, file, at, left: work };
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
                // To the end, so the stream's checksum is verified as before. A capped file's data
                // must end within its cap from its start: one byte more is over the budget.
                s.left = if capped { max_blobs.checked_sub(s.pos).ok_or(FormatError::TooBig)? } else { max_blobs };
                s.skip(if capped { s.left.saturating_add(1) } else { max_blobs })?;
            }
        }
        Ok(out)
    }
}

/// Reads `r` in steps of `chunk` bytes up to its first NUL and as many bytes as the marker has from
/// there, or to its end → what was read, and whether it has a NUL. A JSON text has none, so without
/// one there is no marker. `Err(None)`: more than `max` bytes and no NUL among them.
fn up_to_marker(r: &mut impl Read, chunk: u64, max: u64) -> Result<(Vec<u8>, bool), Option<io::Error>> {
    let mut buf = Vec::new();
    let mut nul = None;
    loop {
        let start = buf.len();
        let n = r.by_ref().take(chunk).read_to_end(&mut buf)?;
        if nul.is_none() {
            nul = buf.get(start..).and_then(|b| memchr::memchr(0, b)).map(|p| p + start);
        }
        if n == 0 || nul.is_some_and(|z| buf.len() >= z + BLOB_MAGIC.len()) {
            return Ok((buf, nul.is_some()));
        }
        if buf.len() as u64 > max.saturating_add(chunk) {
            return Err(None);
        }
    }
}

/// Are the entries at most `each` bytes long each and `all` together? Checked before any is read.
fn within(wanted: &[[u64; 2]], each: u64, all: u64) -> Result<(), FormatError> {
    let mut total = 0u64;
    for &[_, len] in wanted {
        if len > each {
            return Err(FormatError::TooBig);
        }
        total = total.saturating_add(len);
    }
    if total > all { Err(FormatError::TooBig) } else { Ok(()) }
}

/// The data after a compressed file's JSON, being unpacked.
struct Stream<'a> {
    r: Box<dyn Read + 'a>,
    /// Where `r` is in the data after the JSON.
    pos: u64,
    file: Source<'a>,
    /// Where the data after the JSON starts in the unpacked stream.
    at: u64,
    /// Remaining work budget for entries, gaps before them, and any restart from the beginning.
    /// The default is [`MAX_WORK`]. A capped preview budgets only the tail, since it reads one
    /// entry in order. [`Unpacked::within_capped`] also budgets for replaying the JSON.
    left: u64,
}

/// Most bytes unpacked to read a streamed file's entries: the entries and the gaps between them
/// ([`MAX_BLOBS`] in a file a writer made, where they follow each other), and the JSON once more.
/// The entries' lengths alone don't bound it: one byte asked for at a far offset unpacks all
/// that lies before it, and each entry behind the last one starts the stream over (#1699).
const MAX_WORK: u64 = MAX_BLOBS + MAX_JSON;

impl Stream<'_> {
    /// Count `n` bytes unpacked against the budget.
    fn spend(&mut self, n: u64) -> Result<(), FormatError> {
        self.left = self.left.checked_sub(n).ok_or(FormatError::TooBig)?;
        Ok(())
    }

    /// Unpack and drop up to `n` bytes → how many there were.
    fn skip(&mut self, n: u64) -> Result<u64, FormatError> {
        // One byte past the budget at most, so going over it is seen without doing the work.
        let skipped = io::copy(&mut (&mut self.r).take(n.min(self.left.saturating_add(1))), &mut io::sink()).map_err(damaged)?;
        self.spend(skipped)?;
        self.pos += skipped;
        Ok(skipped)
    }

    /// The entry at `offset`, `len` bytes long (`None`: the data ends before it does).
    fn entry(&mut self, offset: u64, len: u64) -> Result<Option<Vec<u8>>, FormatError> {
        if offset < self.pos {
            // Entries out of order or overlapping (only hand-made files): unpack again from the
            // start.
            let mut dec = GzDecoder::new(self.file.reader(0));
            let skipped = io::copy(&mut (&mut dec).take(self.at.min(self.left.saturating_add(1))), &mut io::sink()).map_err(damaged)?;
            self.spend(skipped)?;
            if skipped < self.at {
                return Ok(None);
            }
            self.r = Box::new(dec);
            self.pos = 0;
        }
        let gap = offset - self.pos;
        if self.skip(gap)? < gap {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        let n = usize::try_from(len).map_err(|_| FormatError::TooBig)?;
        // The length is the file's word: reserve up to a bound, and let real data grow the rest.
        bytes.try_reserve_exact(n.min(RESERVE_MAX)).map_err(|_| FormatError::TooBig)?;
        let got = (&mut self.r).take(len.min(self.left.saturating_add(1))).read_to_end(&mut bytes).map_err(damaged)?;
        self.spend(got as u64)?;
        self.pos += got as u64;
        Ok((got as u64 == len).then_some(bytes))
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

    /// A file on disk is read by the rules of the same bytes in memory, whichever way its JSON ends,
    /// and only a marker away from where the writer puts it takes the whole file.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_file_on_disk_reads_as_the_same_bytes_in_memory() {
        use vectorcraft_doc::source::OpenFile;
        let dir = tempfile::tempdir().unwrap();
        // Past the first bytes that tell the format.
        let tail: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let with = |json: &[u8]| [json, crate::BLOB_MAGIC, &tail].concat();
        let n = tail.len() as u64;
        let (plain, odd) = (with(b"{}"), with(b"{}\n"));
        let files = [
            ("uncompressed", plain.clone(), false),
            ("a line break before the marker", odd.clone(), true),
            ("no data", b"{\"a\": 1}".to_vec(), false),
            ("compressed", gzip(&plain), false),
            ("compressed, a line break before the marker", gzip(&odd), false),
            ("compressed, no data", gzip(b"{}"), false),
        ];
        let wanted: [&[[u64; 2]]; 6] =
            [&[[90_000, 10_000], [0, 9]], &[[5, 5], [5, 5]], &[[n, 1], [u64::MAX, 2], [0, n + 1]], &[[n, 0]], &[[0, n], [1, n - 1]], &[]];
        for (what, bytes, whole) in &files {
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
