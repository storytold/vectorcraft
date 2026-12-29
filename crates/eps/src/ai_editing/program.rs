//! The editing program while it is written, before it is compressed: its text, and the binary
//! payloads (images' samples and placed files' previews) that marks in the text stand for. Past
//! [`RAW_BYTES`] the payloads are held packed, each packed one once however often it is written, and
//! [`Program::reader`] gives the program's bytes in order without joining them, so a file with many
//! images takes about the memory of its encoded pixels.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{self, Read};
use std::sync::{Arc, Weak};

/// What marks a binary payload in the program's text: `\u{1}`, its index, `\u{1}`. Strings never
/// hold the byte unescaped, so a mark is never part of one.
pub(super) const PAYLOAD: char = '\u{1}';
const MARK: u8 = PAYLOAD as u8;

/// The most bytes of payloads held as they are; the ones past it are packed.
const RAW_BYTES: usize = 32 << 20;

#[cfg(test)]
thread_local! {
    /// The bytes of payloads held as they are at most on this thread, in place of [`RAW_BYTES`].
    pub(super) static RAW_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(RAW_BYTES) };
    /// The most bytes of payloads held as they are on this thread, and how many were packed.
    pub(super) static PAYLOADS_HELD: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

#[cfg(not(test))]
const fn raw_limit() -> usize {
    RAW_BYTES
}

#[cfg(test)]
fn raw_limit() -> usize {
    RAW_LIMIT.get()
}

/// Bytes compressed quickly for as long as the program is being written.
struct Packed {
    data: Vec<u8>,
    /// How many bytes it unpacks to.
    len: usize,
}

impl Packed {
    fn of(bytes: &[u8]) -> io::Result<Self> {
        use std::io::Write as _;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(bytes)?;
        let mut data = z.finish()?;
        data.shrink_to_fit();
        Ok(Self { data, len: bytes.len() })
    }

    fn reader(&self) -> impl Read + '_ {
        flate2::read::ZlibDecoder::new(self.data.as_slice())
    }

    /// Does this unpack to `bytes`?
    fn holds(&self, bytes: &[u8]) -> bool {
        let mut reader = self.reader();
        let mut buf = vec![0; 64 << 10];
        self.len == bytes.len()
            && bytes.chunks(buf.len()).all(|part| {
                let Some(space) = buf.get_mut(..part.len()) else { return false };
                reader.read_exact(space).is_ok() && *space == *part
            })
    }
}

enum Payload {
    Raw(Vec<u8>),
    Packed(Arc<Packed>),
}

/// The payloads of a program, in the order of their marks' indices.
#[derive(Default)]
pub(super) struct Payloads {
    list: Vec<Payload>,
    /// The bytes held as they are.
    raw: usize,
    /// The packed payloads by the hash of their bytes: the same bytes are packed once. One that no
    /// payload of the list is any more is gone.
    packed: HashMap<u64, Vec<Weak<Packed>>>,
}

impl Payloads {
    pub(super) fn len(&self) -> usize {
        self.list.len()
    }

    /// Adds `bytes` at the next index.
    pub(super) fn push(&mut self, bytes: Vec<u8>) {
        let raw = self.raw.saturating_add(bytes.len());
        let payload = if raw > raw_limit() && !bytes.is_empty() { self.pack(&bytes).map(Payload::Packed) } else { None };
        let payload = payload.unwrap_or_else(|| {
            self.raw = raw;
            Payload::Raw(bytes)
        });
        self.list.push(payload);
        #[cfg(test)]
        PAYLOADS_HELD.set((PAYLOADS_HELD.get().0.max(self.raw), PAYLOADS_HELD.get().1));
    }

    /// `bytes` packed, or the payload that holds the same bytes packed already.
    fn pack(&mut self, bytes: &[u8]) -> Option<Arc<Packed>> {
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let same = self.packed.entry(hasher.finish()).or_default();
        same.retain(|p| p.strong_count() > 0);
        if let Some(p) = same.iter().filter_map(Weak::upgrade).find(|p| p.holds(bytes)) {
            return Some(p);
        }
        let packed = Arc::new(Packed::of(bytes).ok()?);
        same.push(Arc::downgrade(&packed));
        #[cfg(test)]
        PAYLOADS_HELD.set((PAYLOADS_HELD.get().0, PAYLOADS_HELD.get().1 + 1));
        Some(packed)
    }

    /// Leaves payload `index` empty; the others keep their indices. Is there one?
    pub(super) fn empty(&mut self, index: usize) -> bool {
        let Some(payload) = self.list.get_mut(index) else { return false };
        if let Payload::Raw(bytes) = std::mem::replace(payload, Payload::Raw(Vec::new())) {
            self.raw = self.raw.saturating_sub(bytes.len());
        }
        true
    }

    /// How many bytes payload `index` puts in the program.
    pub(super) fn size(&self, index: usize) -> usize {
        match self.list.get(index) {
            Some(Payload::Raw(bytes)) => bytes.len(),
            Some(Payload::Packed(packed)) => packed.len,
            None => 0,
        }
    }

    /// The bytes of payload `index`.
    pub(super) fn bytes(&self, index: usize) -> Option<Vec<u8>> {
        let mut out = vec![];
        self.reader(index)?.read_to_end(&mut out).ok()?;
        Some(out)
    }

    fn reader(&self, index: usize) -> Option<Box<dyn Read + '_>> {
        Some(match self.list.get(index)? {
            Payload::Raw(bytes) => Box::new(bytes.as_slice()),
            Payload::Packed(packed) => Box::new(packed.reader()),
        })
    }
}

/// A whole program.
#[derive(Default)]
pub(super) struct Program {
    /// Its text, one part after the other, with lines ending in LF. A mark is whole in one part.
    pub(super) text: Vec<String>,
    pub(super) payloads: Payloads,
}

impl Program {
    /// The program's bytes: each line ends in CR LF, as in the files users sent (line breaks inside
    /// strings are escaped), and each payload is in place of its mark.
    pub(super) fn reader(&self) -> ProgramReader<'_> {
        ProgramReader { payloads: &self.payloads, parts: self.text.iter(), text: &[], returned: false, payload: None }
    }

    pub(super) fn to_vec(&self) -> io::Result<Vec<u8>> {
        let mut out = vec![];
        self.reader().read_to_end(&mut out)?;
        Ok(out)
    }
}

/// [`Program::reader`].
pub(super) struct ProgramReader<'a> {
    payloads: &'a Payloads,
    parts: std::slice::Iter<'a, String>,
    /// What is left of the part being read.
    text: &'a [u8],
    /// The CR before the line end that `text` starts with has been given.
    returned: bool,
    /// The payload being read.
    payload: Option<Box<dyn Read + 'a>>,
}

impl ProgramReader<'_> {
    /// Goes on to the payload of the mark that `text` starts with. A mark without a payload gives no
    /// bytes.
    fn enter_payload(&mut self) {
        let mut parts = self.text.splitn(3, |b| *b == MARK).skip(1);
        let index = parts.next().and_then(|i| std::str::from_utf8(i).ok()).and_then(|i| i.parse::<usize>().ok());
        self.text = parts.next().unwrap_or_default();
        self.payload = index.and_then(|i| self.payloads.reader(i));
    }
}

impl Read for ProgramReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while let Some(space) = buf.get_mut(filled..).filter(|s| !s.is_empty()) {
            if let Some(payload) = &mut self.payload {
                match payload.read(space)? {
                    0 => self.payload = None,
                    n => filled += n,
                }
                continue;
            }
            let Some(&first) = self.text.first() else {
                let Some(part) = self.parts.next() else { break };
                self.text = part.as_bytes();
                continue;
            };
            if first == MARK {
                self.enter_payload();
                continue;
            }
            if first == b'\n' && !self.returned {
                if let Some(b) = space.first_mut() {
                    *b = b'\r';
                }
                self.returned = true;
                filled += 1;
                continue;
            }
            self.returned = false;
            // Up to the next line end or mark.
            let rest = self.text.get(1..).unwrap_or_default().iter().take(space.len() - 1);
            let len = 1 + rest.take_while(|b| !matches!(**b, b'\n' | MARK)).count();
            let (now, after) = self.text.split_at(len);
            if let Some(space) = space.get_mut(..len) {
                space.copy_from_slice(now);
            }
            self.text = after;
            filled += len;
        }
        Ok(filled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `len` bytes that repeat nothing for a while, the same for a `seed`.
    fn bytes(len: usize, seed: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * i + seed) % 251) as u8).collect()
    }

    fn with_raw_limit<T>(limit: usize, f: impl FnOnce() -> T) -> T {
        RAW_LIMIT.set(limit);
        let out = f();
        RAW_LIMIT.set(RAW_BYTES);
        out
    }

    fn payloads(list: &[Vec<u8>]) -> Payloads {
        let mut payloads = Payloads::default();
        for p in list {
            payloads.push(p.clone());
        }
        payloads
    }

    /// A program reads the same whatever the reads ask for, with its payloads held as they are or
    /// packed: lines end in CR LF, the payloads' own line ends stay, and an emptied payload and a mark
    /// without one give nothing.
    #[test]
    fn a_program_reads_as_its_text_with_the_payloads_in_place() {
        let list = [b"\n\x01raw\n".to_vec(), bytes(70_000, 1), b"gone".to_vec(), vec![]];
        let text = vec!["one\n\u{1}0\u{1}two\u{1}1\u{1}\n".to_string(), "\n\n\u{1}2\u{1}\u{1}3\u{1}\u{1}9\u{1}end".to_string()];
        let mut want = b"one\r\n\n\x01raw\ntwo".to_vec();
        want.extend_from_slice(&list[1]);
        want.extend_from_slice(b"\r\n\r\n\r\nend");
        for limit in [usize::MAX, 10, 0] {
            let mut payloads = with_raw_limit(limit, || payloads(&list));
            assert!(payloads.empty(2) && !payloads.empty(4));
            let program = Program { text: text.clone(), payloads };
            assert!(program.to_vec().unwrap() == want, "{limit}");
            for size in [1, 2, 7, 65_536] {
                let (mut got, mut buf) = (vec![], vec![0; size]);
                let mut reader = program.reader();
                while let n @ 1.. = reader.read(&mut buf).unwrap() {
                    got.extend_from_slice(&buf[..n]);
                }
                assert!(got == want, "{limit}, {size} at a time");
            }
        }
    }

    /// Past the limit payloads are packed, the same bytes once, and an emptied payload gives its room
    /// back.
    #[test]
    fn payloads_past_the_limit_are_packed_once() {
        let (a, b) = (bytes(3000, 1), bytes(3000, 2));
        with_raw_limit(4000, || {
            PAYLOADS_HELD.set((0, 0));
            let mut p = payloads(&[a.clone(), b.clone(), a.clone(), b.clone(), b.clone()]);
            assert_eq!(p.raw, 3000);
            assert_eq!(PAYLOADS_HELD.get(), (3000, 2), "the most held as they are, and the payloads packed");
            for (i, want) in [&a, &b, &a, &b, &b].into_iter().enumerate() {
                assert!(p.bytes(i).as_ref() == Some(want), "{i}");
            }
            assert!(p.empty(0) && p.empty(3));
            assert_eq!((p.raw, p.bytes(3), p.bytes(4)), (0, Some(vec![]), Some(b.clone())));
            p.push(a.clone());
            assert_eq!(p.raw, 3000, "held as it is again");
            assert_eq!(p.bytes(9), None);
            // `a` was packed at index 2 alone: once emptied, its packed bytes are gone.
            assert!(p.empty(2));
            assert_eq!(p.packed.values().flatten().filter(|w| w.strong_count() > 0).count(), 1);
        });
    }
}
