//! The editing data's Zstandard compression (RFC 8878): one frame, in which bytes that came before
//! are copied, however many blocks back they are. An image placed several times, or written again
//! as an object's editable original, so mostly takes the space of its samples once.

use ruzstd::encoding::{CompressionLevel, FrameCompressor, Matcher, Sequence};

/// The most bytes in a block (RFC 8878, section 3.1.1.2.3).
const BLOCK: usize = 128 << 10;
/// The shortest copy worth a sequence of its own.
const MIN_COPY: usize = 5;
/// How far back a short copy is looked for, and the smallest window a frame is written with.
const NEAR: usize = BLOCK;
/// How far back a long one is: the largest window the `.ai` reader takes (`import/ai.rs`).
const FAR: usize = 64 << 20;
/// The bytes hashed together to find a long copy. A copy of twice as many holds a whole chunk.
const CHUNK: usize = 512;
/// The most literals in a block the encoder leaves uncompressed.
const RAW_LITERALS: usize = 1024;
/// The base of the hash of [`CHUNK`] bytes, and the multiplier of every table index (odd).
const BASE: u64 = 0x9E37_79B9_7F4A_7C15;
/// Bits of the index into the table of recent positions.
const NEAR_BITS: u32 = 16;

/// `data` as a Zstandard frame.
pub(super) fn compress(data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut frame = FrameCompressor::new_with_matcher(Copies::new(data), CompressionLevel::Fastest);
    frame.set_source(data);
    frame.set_drain(&mut out);
    frame.compress();
    out
}

/// `len` bytes of the data at `at` that are also `back` bytes before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Repeat {
    at: usize,
    back: usize,
    len: usize,
}

/// How many bytes `a` and `b` start with in common.
fn common(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

/// The long repeats in `data`, in order and apart from each other: at least [`CHUNK`] bytes each, at
/// most `far` bytes after the bytes they repeat. Runs of one byte, which near copies hold, are
/// left out.
fn repeats(data: &[u8], far: usize) -> Vec<Repeat> {
    let Some(first) = data.get(..CHUNK) else { return vec![] };
    // The hash of the `CHUNK` bytes at each position, from the one before it, and how many bytes
    // they end with that are the same. The positions within `far` bytes back that are multiples of
    // `CHUNK` (oldest first), the last of them by the hash of its bytes, and a bit for each hash's
    // top bits, set when one of them has had it.
    let mut hash = first.iter().fold(0u64, |h, b| h.wrapping_mul(BASE).wrapping_add(u64::from(*b)));
    let mut run = first.iter().rev().take_while(|b| **b == first[CHUNK - 1]).count();
    let leaving = (0..CHUNK).fold(1u64, |w, _| w.wrapping_mul(BASE));
    let bits = (data.len().min(far) / CHUNK).next_power_of_two().ilog2() + 3;
    let mut seen = vec![false; 1 << bits];
    let mut chunks = std::collections::HashMap::new();
    let mut order = std::collections::VecDeque::new();
    let mut found = vec![];
    let mut free = 0;
    for at in 0..=data.len() - CHUNK {
        if at > 0 {
            let (gone, last) = (data[at - 1], data[at + CHUNK - 1]);
            hash = hash.wrapping_mul(BASE).wrapping_add(u64::from(last)).wrapping_sub(u64::from(gone).wrapping_mul(leaving));
            run = if last == data[at + CHUNK - 2] { run + 1 } else { 1 };
        }
        while let Some(&(from, h)) = order.front().filter(|(from, _)| at - from > far) {
            order.pop_front();
            if chunks.get(&h) == Some(&from) {
                chunks.remove(&h);
            }
        }
        let bit = (hash.wrapping_mul(BASE) >> (u64::BITS - bits)) as usize;
        if at >= free
            && run < CHUNK
            && seen[bit]
            && let Some(&from) = chunks.get(&hash)
            && data[from..from + CHUNK] == data[at..at + CHUNK]
        {
            let before = data[..from].iter().rev().zip(data[free..at].iter().rev()).take_while(|(a, b)| a == b).count();
            let len = CHUNK + common(&data[from + CHUNK..], &data[at + CHUNK..]);
            found.push(Repeat { at: at - before, back: at - from, len: before + len });
            free = at + len;
        }
        if at.is_multiple_of(CHUNK) {
            seen[bit] = true;
            chunks.insert(hash, at);
            order.push_back((at, hash));
        }
    }
    found
}

/// The index of `bytes` in the table of recent positions.
fn near_slot(bytes: [u8; MIN_COPY]) -> usize {
    let [a, b, c, d, e] = bytes;
    (u64::from_le_bytes([a, b, c, d, e, 0, 0, 0]).wrapping_mul(BASE) >> (u64::BITS - NEAR_BITS)) as usize
}

/// The copies a frame of `data` is made of: its long repeats, and between them short ones at most
/// [`NEAR`] bytes back.
struct Copies<'a> {
    data: &'a [u8],
    repeats: Vec<Repeat>,
    /// The first of `repeats` that may reach past the block before.
    next: usize,
    /// The block being written: `data[start..end]`.
    start: usize,
    end: usize,
    /// The last position, plus one, of bytes with each index ([`near_slot`]).
    recent: Vec<usize>,
    /// The buffer the blocks are read into.
    space: Vec<u8>,
}

impl<'a> Copies<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, repeats: repeats(data, FAR), next: 0, start: 0, end: 0, recent: vec![], space: vec![] }
    }

    /// Remember the bytes at `at`; the position before it that was remembered with their index.
    fn remember(&mut self, at: usize) -> Option<usize> {
        let bytes = self.data.get(at..).and_then(|d| d.first_chunk::<MIN_COPY>())?;
        std::mem::replace(self.recent.get_mut(near_slot(*bytes))?, at + 1).checked_sub(1)
    }

    /// How far back the bytes at `at` are found, and how many of them up to `until`.
    fn near(&mut self, at: usize, until: usize) -> Option<(usize, usize)> {
        let from = self.remember(at)?;
        (at - from <= NEAR).then(|| (at - from, common(&self.data[from..], &self.data[at..until])))
    }
}

impl Matcher for Copies<'_> {
    fn get_next_space(&mut self) -> Vec<u8> {
        let mut space = std::mem::take(&mut self.space);
        space.resize(BLOCK, 0);
        space
    }

    fn get_last_space(&mut self) -> &[u8] {
        &self.data[self.start..self.end]
    }

    fn commit_space(&mut self, space: Vec<u8>) {
        self.start = self.end;
        self.end = (self.start + space.len()).min(self.data.len());
        self.space = space;
    }

    fn skip_matching(&mut self) {}

    fn start_matching(&mut self, mut handle_sequence: impl for<'s> FnMut(Sequence<'s>)) {
        let data = self.data;
        let (mut at, mut literals) = (self.start, self.start);
        let mut copies: Vec<(&[u8], usize, usize)> = vec![];
        // A block's first byte isn't copied: the encoder panics on a block whose copies all have no
        // literals before them.
        if at < self.end {
            self.remember(at);
            at += 1;
        }
        while at < self.end {
            while self.repeats.get(self.next).is_some_and(|r| r.at + r.len <= at) {
                self.next += 1;
            }
            let copy = match self.repeats.get(self.next).copied() {
                Some(r) if r.at <= at => Some((r.back, (r.at + r.len).min(self.end) - at)),
                r => self.near(at, r.map_or(self.end, |r| r.at.min(self.end))),
            };
            let Some((offset, match_len)) = copy.filter(|(_, len)| *len >= MIN_COPY) else {
                at += 1;
                continue;
            };
            copies.push((&data[literals..at], offset, match_len));
            // The end of a copy starts the next one.
            for i in (at + 1).max((at + match_len).saturating_sub(BLOCK / 4))..at + match_len {
                self.remember(i);
            }
            at += match_len;
            literals = at;
        }
        let mut rest = &data[literals..self.end];
        // Nor does it compress literals that are all one byte: such a block is written without
        // copies (one of a single byte throughout doesn't come here).
        let all = || copies.iter().flat_map(|(literals, ..)| *literals).chain(rest);
        if all().count() > RAW_LITERALS && all().all(|b| *b == data[self.start]) {
            copies.clear();
            rest = &data[self.start..self.end];
        }
        for (literals, offset, match_len) in copies {
            handle_sequence(Sequence::Triple { literals, offset, match_len });
        }
        if !rest.is_empty() {
            handle_sequence(Sequence::Literals { literals: rest });
        }
    }

    fn reset(&mut self, _: CompressionLevel) {
        (self.next, self.start, self.end) = (0, 0, 0);
        self.recent.clear();
        self.recent.resize(1 << NEAR_BITS, 0);
    }

    fn window_size(&self) -> u64 {
        self.repeats.iter().map(|r| r.back).fold(NEAR, usize::max).next_power_of_two() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `len` bytes without a pattern, the same each time for a `seed`.
    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(BASE) | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 32) as u8
            })
            .collect()
    }

    /// The bytes of frame `frame`, read back within the window the `.ai` reader takes.
    fn decompressed(frame: &[u8]) -> Vec<u8> {
        let mut src = frame;
        let mut out = vec![];
        let mut decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(&mut src, FAR as u64).unwrap();
        std::io::Read::read_to_end(&mut decoder, &mut out).unwrap();
        out
    }

    fn fastest(data: &[u8]) -> usize {
        ruzstd::encoding::compress_to_vec(data, CompressionLevel::Fastest).len()
    }

    #[test]
    fn bytes_repeated_many_blocks_later_are_written_once() {
        let photo = noise(700_000, 1);
        let between = noise(300_000, 2);
        let data = [photo.as_slice(), &between, &photo, b"another object", &photo].concat();
        let frame = compress(&data);
        assert!(decompressed(&frame) == data);
        let once = photo.len() + between.len();
        assert!(frame.len() < once + once / 100, "{} bytes for {once}", frame.len());
    }

    #[test]
    fn every_length_of_data_reads_back() {
        let text: Vec<u8> = (0..40_000).flat_map(|i| format!("{} {} L\r\n", i % 613, i * 7 % 1009).into_bytes()).collect();
        let lengths = [0, 1, 4, 5, 6, 1025, CHUNK, 2 * CHUNK + 1, BLOCK - 1, BLOCK, BLOCK + 1, BLOCK + 3, 2 * BLOCK, 3 * BLOCK + 7];
        for source in [text, noise(400_000, 3), vec![7; 400_000]] {
            for len in lengths {
                let data = &source[..len];
                assert!(decompressed(&compress(data)) == data, "{len} bytes");
            }
        }
    }

    /// Copies that start and end anywhere in a block, the last few bytes of one in the next block.
    #[test]
    fn a_repeat_across_blocks_reads_back() {
        let part = noise(BLOCK + 3000, 4);
        for shift in [0, 1, 2, 3, 4, 5, 2999, 3000, 3001] {
            let data = [part.as_slice(), &noise(BLOCK - 6000 + shift, 5), &part].concat();
            let frame = compress(&data);
            assert!(decompressed(&frame) == data, "shifted by {shift}");
            assert!(frame.len() < part.len() + BLOCK, "{} bytes shifted by {shift}", frame.len());
        }
    }

    /// A block made of copies from the block before, with the same byte before each of them.
    #[test]
    fn a_block_with_one_byte_between_copies_reads_back() {
        let part = noise(BLOCK, 12);
        let mut data = part.clone();
        // The blocks' first bytes are 0 too.
        data[0] = 0;
        for i in 0..BLOCK / 50 {
            data.push(0);
            let from = (i * 7919) % (BLOCK - 49);
            data.extend_from_slice(&part[from..from + 49]);
        }
        data.resize(2 * BLOCK, 0);
        assert!(decompressed(&compress(&data)) == data);
    }

    /// Data of random bytes, runs of one byte and copies of what came before, in random lengths.
    #[test]
    fn mixed_data_reads_back() {
        let mut x = 11u32;
        let mut random = |n: usize| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) as usize % n
        };
        for case in 0..60 {
            let mut data = vec![];
            while data.len() < 3 * BLOCK {
                let most = [4, 40, 4000, 200_000][random(4)];
                let len = 1 + random(most);
                let byte = random(256) as u8;
                match random(4) {
                    0 => data.extend(noise(len, u64::from(byte))),
                    1 => data.extend(noise(len, u64::from(byte)).iter().map(|b| b & 3)),
                    2 => data.resize(data.len() + len, byte),
                    _ => {
                        let from = random(data.len() + 1);
                        let to = (from + len).min(data.len());
                        data.extend_from_within(from..to);
                    }
                }
            }
            let frame = compress(&data);
            assert!(decompressed(&frame) == data, "case {case}");
            assert!(frame.len() < data.len() + 100, "case {case}: {} bytes for {}", frame.len(), data.len());
        }
    }

    #[test]
    fn repeats_are_whole_and_within_reach() {
        let part = noise(3 * CHUNK, 6);
        let gap = noise(5000, 7);
        let data = [&gap[..100], &part, &gap, &part, b"end"].concat();
        let back = part.len() + gap.len();
        assert_eq!(repeats(&data, FAR), [Repeat { at: 100 + back, back, len: part.len() }]);
        assert_eq!(repeats(&data, back), repeats(&data, FAR));
        assert_eq!(repeats(&data, back - 1), [], "past the reach");
        assert_eq!(repeats(&gap[..CHUNK - 1], FAR), []);
        // A run of one byte is a near copy of itself.
        assert_eq!(repeats(&[data.as_slice(), &[9; 4 * CHUNK]].concat(), FAR), repeats(&data, FAR));
        let run = [part.as_slice(), &[9; 100_000], &part].concat();
        assert_eq!(repeats(&run, FAR), [Repeat { at: part.len() + 100_000, back: part.len() + 100_000, len: part.len() }]);
    }

    /// Only data with a far repeat asks its reader for a larger window.
    #[test]
    fn the_window_reaches_the_farthest_repeat() {
        // Twice a chunk, starting between two chunks.
        let part = noise(2 * CHUNK, 8);
        let near = [part.as_slice(), &part].concat();
        assert_eq!(Copies::new(&near).window_size(), NEAR as u64);
        let far = [b"%", part.as_slice(), &noise(BLOCK, 9), &part].concat();
        assert_eq!(Copies::new(&far).window_size(), 2 * NEAR as u64);
    }

    #[test]
    fn art_without_repeats_is_no_larger() {
        let text: Vec<u8> = (0..60_000u32).flat_map(|i| format!("{} {} L\r\n", i.wrapping_mul(2_654_435_761) % 9973, i % 613).into_bytes()).collect();
        let (ours, theirs) = (compress(&text).len(), fastest(&text));
        assert!(ours <= theirs, "{ours} bytes, not {theirs}");
    }
}
