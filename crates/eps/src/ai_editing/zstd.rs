//! The editing data's Zstandard compression (RFC 8878): one frame, in which bytes that came before
//! are copied, however many blocks back they are. An image placed several times, or written again
//! as an object's editable original, so mostly takes the space of its samples once. The data is
//! compressed as it is read, with as much of it held as copies reach back to.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read};
use std::rc::Rc;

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

/// How far past the block being written the data is read, to find the long repeats that start in it.
const AHEAD: usize = BLOCK;
/// How many bytes that no copy reaches back to any more are held before they are dropped.
const SLACK: usize = 16 << 20;
/// Where a frame's window descriptor is, after the magic number and the frame header descriptor
/// (RFC 8878, section 3.1.1.1).
const WINDOW_DESCRIPTOR: usize = 5;

#[cfg(test)]
thread_local! {
    /// The most bytes of the data a [`Window`] has held on this thread.
    static MOST_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Writes the data `src` gives after `out` as a Zstandard frame. The data is read as it is
/// compressed, and as much of it as copies reach back to is held.
pub(super) fn compress(src: impl Read, out: Vec<u8>) -> io::Result<Vec<u8>> {
    compress_within(src, out, FAR, SLACK)
}

/// [`compress`] with copies at most `far` bytes back, dropping the data past that `slack` bytes at a
/// time.
fn compress_within(src: impl Read, mut out: Vec<u8>, far: usize, slack: usize) -> io::Result<Vec<u8>> {
    let frame_at = out.len();
    let window = Rc::new(RefCell::new(Window::new(src, far, slack)));
    let mut frame = FrameCompressor::new_with_matcher(Copies::new(window.clone()), CompressionLevel::Fastest);
    frame.set_source(Blocks(window.clone(), 0));
    frame.set_drain(&mut out);
    frame.compress();
    drop(frame);
    let mut window = window.borrow_mut();
    if let Some(e) = window.error.take() {
        return Err(e);
    }
    // How far back the farthest repeat is, is known once all of the data is read: the frame asks its
    // reader for a window that reaches it.
    let size = window.repeats.farthest.max(NEAR).next_power_of_two();
    if let Some(b) = out.get_mut(frame_at + WINDOW_DESCRIPTOR) {
        *b = ((size.ilog2() - 10) as u8) << 3;
    }
    Ok(out)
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

/// The long repeats in the data, in order and apart from each other, found as it is read: at least
/// [`CHUNK`] bytes each, at most `far` bytes after the bytes they repeat. Runs of one byte, which
/// near copies hold, are left out.
struct Repeats {
    far: usize,
    /// Those that may reach past the blocks written.
    found: VecDeque<Repeat>,
    /// The last one found goes on to the end of the data read, and perhaps past it.
    open: bool,
    /// Where the last one found ends.
    free: usize,
    /// How far back the farthest one is.
    farthest: usize,
    /// The next position to look for one at.
    at: usize,
    /// The hash of the [`CHUNK`] bytes at the position before `at`, and how many bytes they end with
    /// that are the same.
    hash: u64,
    run: usize,
    /// What the first of the bytes hashed is multiplied by when it leaves them.
    leaving: u64,
    /// The positions within `far` bytes back that are multiples of [`CHUNK`], oldest first, each with
    /// the hash of its bytes, and the last of them by that hash.
    order: VecDeque<(usize, u64)>,
    chunks: HashMap<u64, usize>,
    /// A flag for the top `bits` bits of a hash, set when one of the chunks has had it.
    seen: Vec<bool>,
    bits: u32,
}

impl Repeats {
    fn new(far: usize) -> Self {
        let bits = (far / CHUNK).next_power_of_two().ilog2() + 3;
        Self {
            far,
            found: VecDeque::new(),
            open: false,
            free: 0,
            farthest: 0,
            at: 0,
            hash: 0,
            run: 0,
            leaving: (0..CHUNK).fold(1u64, |w, _| w.wrapping_mul(BASE)),
            order: VecDeque::new(),
            chunks: HashMap::new(),
            seen: vec![false; 1 << bits],
            bits,
        }
    }

    /// Goes on to the end of what is read, `data`, whose first byte is at `base`. The blocks up to
    /// `written` are, and no repeat found from here on starts before it.
    fn scan(&mut self, data: &[u8], base: usize, written: usize) {
        let end = base + data.len();
        if self.open
            && let Some(r) = self.found.back_mut()
        {
            let from = r.at + r.len - base;
            r.len += common(&data[from - r.back..], &data[from..]);
            self.free = r.at + r.len;
            self.open = self.free == end;
        }
        let (leaving, mut hash, mut run) = (self.leaving, self.hash, self.run);
        while self.at + CHUNK <= end {
            let at = self.at;
            let here = at - base;
            let chunk = &data[here..here + CHUNK];
            let last = chunk[CHUNK - 1];
            if at > 0 {
                let gone = data[here - 1];
                hash = hash.wrapping_mul(BASE).wrapping_add(u64::from(last)).wrapping_sub(u64::from(gone).wrapping_mul(leaving));
                run = if last == chunk[CHUNK - 2] { run + 1 } else { 1 };
            } else {
                hash = chunk.iter().fold(0u64, |h, b| h.wrapping_mul(BASE).wrapping_add(u64::from(*b)));
                run = chunk.iter().rev().take_while(|b| **b == last).count();
            }
            while let Some(&(from, h)) = self.order.front().filter(|(from, _)| at - from > self.far) {
                self.order.pop_front();
                if self.chunks.get(&h) == Some(&from) {
                    self.chunks.remove(&h);
                }
            }
            let bit = (hash.wrapping_mul(BASE) >> (u64::BITS - self.bits)) as usize;
            if at >= self.free
                && run < CHUNK
                && self.seen[bit]
                && let Some(&from) = self.chunks.get(&hash)
                && data[from - base..][..CHUNK] == *chunk
            {
                let since = self.free.max(written) - base;
                let before = data[..from - base].iter().rev().zip(data[since.min(here)..here].iter().rev()).take_while(|(a, b)| a == b).count();
                let len = CHUNK + common(&data[from - base + CHUNK..], &data[here + CHUNK..]);
                self.found.push_back(Repeat { at: at - before, back: at - from, len: before + len });
                self.farthest = self.farthest.max(at - from);
                self.free = at + len;
                self.open = self.free == end;
            }
            if at.is_multiple_of(CHUNK) {
                self.seen[bit] = true;
                self.chunks.insert(hash, at);
                self.order.push_back((at, hash));
            }
            self.at += 1;
        }
        (self.hash, self.run) = (hash, run);
    }
}

/// The part of the data that is held: from the bytes copies in the block being written reach back
/// to, to [`AHEAD`] bytes past it.
struct Window<R> {
    src: R,
    /// Why `src` stopped before its end. The frame is then left as it is.
    error: Option<io::Error>,
    ended: bool,
    data: Vec<u8>,
    /// Where `data` starts.
    base: usize,
    slack: usize,
    repeats: Repeats,
}

impl<R: Read> Window<R> {
    fn new(src: R, far: usize, slack: usize) -> Self {
        // A near copy is found whatever `far` is.
        let far = far.max(NEAR);
        Self { src, error: None, ended: false, data: vec![], base: 0, slack, repeats: Repeats::new(far) }
    }

    /// Reads on up to `to`, or the end of the data. The blocks up to `written` are.
    fn fill(&mut self, to: usize, written: usize) {
        let more = to.saturating_sub(self.base + self.data.len());
        if more == 0 || self.ended {
            return;
        }
        let gone = written.saturating_sub(self.repeats.far).saturating_sub(self.base);
        if gone >= self.slack {
            self.data.drain(..gone);
            self.base += gone;
        }
        let need = self.data.len() + more;
        if need > self.data.capacity() {
            // Twice as much each time, up to the most that is held.
            let most = self.repeats.far + self.slack + 2 * BLOCK + AHEAD;
            self.data.reserve_exact((2 * self.data.capacity()).min(most).max(need) - self.data.len());
        }
        match self.src.by_ref().take(more as u64).read_to_end(&mut self.data) {
            Ok(n) => self.ended = n < more,
            Err(e) => (self.ended, self.error) = (true, Some(e)),
        }
        #[cfg(test)]
        MOST_HELD.set(MOST_HELD.get().max(self.data.len()));
        self.repeats.scan(&self.data, self.base, written);
    }
}

/// The data of a [`Window`], given to the encoder a block at a time, and how much of it has been.
struct Blocks<R>(Rc<RefCell<Window<R>>>, usize);

impl<R: Read> Read for Blocks<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut window = self.0.borrow_mut();
        let start = self.1;
        window.fill(start + buf.len() + AHEAD, start);
        let data = window.data.get(start - window.base..).unwrap_or_default();
        let len = data.len().min(buf.len());
        if let (Some(to), Some(from)) = (buf.get_mut(..len), data.get(..len)) {
            to.copy_from_slice(from);
        }
        self.1 += len;
        Ok(len)
    }
}

/// The index of `bytes` in the table of recent positions.
fn near_slot(bytes: [u8; MIN_COPY]) -> usize {
    let [a, b, c, d, e] = bytes;
    (u64::from_le_bytes([a, b, c, d, e, 0, 0, 0]).wrapping_mul(BASE) >> (u64::BITS - NEAR_BITS)) as usize
}

/// The last position of bytes with each index ([`near_slot`]).
struct Recent(Vec<Option<usize>>);

impl Recent {
    /// Remember the bytes at `at` of `data`, whose first byte is at `base`; the position before it
    /// that was remembered with their index.
    fn remember(&mut self, data: &[u8], base: usize, at: usize) -> Option<usize> {
        let bytes = data.get(at - base..).and_then(|d| d.first_chunk::<MIN_COPY>())?;
        self.0.get_mut(near_slot(*bytes))?.replace(at)
    }

    /// How far back the bytes at `at` are found, and how many of them up to `until`.
    fn near(&mut self, data: &[u8], base: usize, at: usize, until: usize) -> Option<(usize, usize)> {
        let from = self.remember(data, base, at)?;
        (at - from <= NEAR).then(|| (at - from, common(&data[from - base..], &data[at - base..until - base])))
    }
}

/// The copies a frame of the data of `window` is made of: its long repeats, and between them short
/// ones at most [`NEAR`] bytes back.
struct Copies<R> {
    window: Rc<RefCell<Window<R>>>,
    /// Where the block being written starts and ends.
    start: usize,
    end: usize,
    recent: Recent,
    /// The buffer the blocks are read into, which holds the last one.
    space: Vec<u8>,
}

impl<R> Copies<R> {
    fn new(window: Rc<RefCell<Window<R>>>) -> Self {
        Self { window, start: 0, end: 0, recent: Recent(vec![]), space: vec![] }
    }
}

impl<R> Matcher for Copies<R> {
    fn get_next_space(&mut self) -> Vec<u8> {
        let mut space = std::mem::take(&mut self.space);
        space.resize(BLOCK, 0);
        space
    }

    fn get_last_space(&mut self) -> &[u8] {
        &self.space
    }

    fn commit_space(&mut self, space: Vec<u8>) {
        self.start = self.end;
        self.end = self.start + space.len();
        self.space = space;
    }

    fn skip_matching(&mut self) {}

    fn start_matching(&mut self, mut handle_sequence: impl for<'s> FnMut(Sequence<'s>)) {
        let mut window = self.window.borrow_mut();
        let Window { data, base, repeats, .. } = &mut *window;
        let (data, base) = (data.as_slice(), *base);
        let (recent, end) = (&mut self.recent, self.end);
        let block = self.space.as_slice();
        let start = self.start;
        let (mut at, mut literals) = (start, start);
        let mut copies: Vec<(&[u8], usize, usize)> = vec![];
        // A block's first byte isn't copied: the encoder panics on a block whose copies all have no
        // literals before them.
        if at < end {
            recent.remember(data, base, at);
            at += 1;
        }
        while at < end {
            while repeats.found.front().is_some_and(|r| r.at + r.len <= at) {
                repeats.found.pop_front();
            }
            let copy = match repeats.found.front().copied() {
                Some(r) if r.at <= at => Some((r.back, (r.at + r.len).min(end) - at)),
                r => recent.near(data, base, at, r.map_or(end, |r| r.at.min(end))),
            };
            let Some((offset, match_len)) = copy.filter(|(_, len)| *len >= MIN_COPY) else {
                at += 1;
                continue;
            };
            copies.push((&block[literals - start..at - start], offset, match_len));
            // The end of a copy starts the next one.
            for i in (at + 1).max((at + match_len).saturating_sub(BLOCK / 4))..at + match_len {
                recent.remember(data, base, i);
            }
            at += match_len;
            literals = at;
        }
        let mut rest = &block[literals - start..];
        // Nor does it compress literals that are all one byte: such a block is written without
        // copies (one of a single byte throughout doesn't come here).
        let all = || copies.iter().flat_map(|(literals, ..)| *literals).chain(rest);
        if all().count() > RAW_LITERALS && all().all(|b| Some(b) == block.first()) {
            copies.clear();
            rest = block;
        }
        for (literals, offset, match_len) in copies {
            handle_sequence(Sequence::Triple { literals, offset, match_len });
        }
        if !rest.is_empty() {
            handle_sequence(Sequence::Literals { literals: rest });
        }
    }

    fn reset(&mut self, _: CompressionLevel) {
        (self.start, self.end) = (0, 0);
        self.recent.0.clear();
        self.recent.0.resize(1 << NEAR_BITS, None);
    }

    /// The smallest one; [`compress_within`] puts the frame's own in its place.
    fn window_size(&self) -> u64 {
        NEAR as u64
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

    fn compress(data: &[u8]) -> Vec<u8> {
        super::compress(data, vec![]).unwrap()
    }

    /// The window frame `frame` asks its reader for.
    fn window(frame: &[u8]) -> usize {
        1 << (10 + (frame[WINDOW_DESCRIPTOR] >> 3))
    }

    /// The long repeats in `data`, scanned `step` bytes at a time.
    fn repeats_by(data: &[u8], far: usize, step: usize) -> Vec<Repeat> {
        let mut repeats = Repeats::new(far);
        for end in (step..data.len()).step_by(step).chain([data.len()]) {
            repeats.scan(&data[..end], 0, 0);
        }
        repeats.found.into()
    }

    fn repeats(data: &[u8], far: usize) -> Vec<Repeat> {
        repeats_by(data, far, data.len().max(1))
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
        // The same ones are found however the data comes in.
        for step in [1, 100, CHUNK, 3 * CHUNK + 1] {
            assert_eq!(repeats_by(&data, FAR, step), repeats(&data, FAR), "{step} bytes at a time");
            assert_eq!(repeats_by(&run, FAR, step), repeats(&run, FAR), "{step} bytes at a time");
        }
    }

    /// The data held stays within how far back copies reach and what is read ahead, however long the
    /// data is, and the frame reads back with the repeats within reach copied.
    #[test]
    fn long_data_is_compressed_a_window_at_a_time() {
        let (far, slack) = (3 * BLOCK, BLOCK / 2);
        // Each stretch comes again two blocks later, within reach, and again far out of it.
        let parts: Vec<Vec<u8>> = (0..4).map(|seed| noise(2 * BLOCK, 20 + seed)).collect();
        let data = [0, 0, 1, 1, 2, 2, 3, 3, 0, 1, 2, 3, 0, 0].map(|i| parts[i].as_slice()).concat();
        MOST_HELD.set(0);
        let frame = compress_within(data.as_slice(), vec![], far, slack).unwrap();
        assert!(decompressed(&frame) == data);
        let most = far + slack + 3 * BLOCK;
        assert!(MOST_HELD.get() <= most, "{} bytes held of {}, at most {most}", MOST_HELD.get(), data.len());
        assert_eq!(window(&frame), 2 * BLOCK);
        // Nine stretches aren't within reach of an earlier one.
        assert!(frame.len() < 9 * 2 * BLOCK + BLOCK / 8, "{} bytes", frame.len());
    }

    /// An error of the data's source is the result, and what was there before the frame stays
    /// before it.
    #[test]
    fn a_source_that_fails_is_an_error() {
        struct Fails;
        impl Read for Fails {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("no more"))
            }
        }
        let part = noise(BLOCK, 13);
        assert_eq!(super::compress(part.as_slice().chain(Fails), vec![]).unwrap_err().to_string(), "no more");
        let after = super::compress(part.as_slice(), b"before".to_vec()).unwrap();
        assert_eq!(&after[..6], b"before");
        assert!(after[6..] == compress(&part));
    }

    /// Only data with a far repeat asks its reader for a larger window.
    #[test]
    fn the_window_reaches_the_farthest_repeat() {
        // Twice a chunk, starting between two chunks.
        let part = noise(2 * CHUNK, 8);
        let near = [part.as_slice(), &part].concat();
        assert_eq!(window(&compress(&near)), NEAR);
        let far = [b"%", part.as_slice(), &noise(BLOCK, 9), &part].concat();
        assert_eq!(window(&compress(&far)), 2 * NEAR);
    }

    #[test]
    fn art_without_repeats_is_no_larger() {
        let text: Vec<u8> = (0..60_000u32).flat_map(|i| format!("{} {} L\r\n", i.wrapping_mul(2_654_435_761) % 9973, i % 613).into_bytes()).collect();
        let (ours, theirs) = (compress(&text).len(), fastest(&text));
        assert!(ours <= theirs, "{ours} bytes, not {theirs}");
    }
}
