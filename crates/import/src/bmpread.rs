//! Reading a BMP file a band of rows at a time. The `image` crate decodes the pixels: each band is given
//! to it as a BMP file of that many rows, whose image data is the band's part of the file's. The rows of
//! uncompressed image data have one length. Run-length encoded image data is read once from start to end
//! to find where each band starts. The file is untrusted: every read is checked.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::ops::Range;

use vectorcraft_doc::cancel;
use vectorcraft_doc::source::Source;

use super::Result;
use super::by_rows::Part;
use super::load::err;
use super::window::Window;

/// The bytes at the start of a file that hold its headers, color masks and palette: 14 of the file
/// header, at most 124 of the image header and 12 of masks, and 256 colors of 4 bytes.
const HEADERS: usize = 14 + 124 + 12 + 1024;

/// The message for run-length encoded image data that ends before the image does.
const TRUNCATED: &str = "the BMP file is cut short";

/// The message for run-length encoded image data that goes past the image's edges.
pub(super) const BAD_DATA: &str = "the BMP file's image data is damaged";

/// The code that ends run-length encoded image data and leaves the rest of the image unwritten.
const END: [u8; 2] = [0, 1];

/// Is the BMP file that starts with `head` run-length encoded? Only headers of 40 bytes or more say
/// how a file is compressed.
pub(super) fn is_run_length_encoded(head: &[u8]) -> bool {
    long(head, 14).is_some_and(|header| header >= 40) && matches!(long(head, 30), Some(1 | 2))
}

/// Whether the BMP file that starts with `head` stores its rows from the top.
pub(super) fn is_top_down(head: &[u8]) -> bool {
    long(head, 14) != Some(12) && long(head, 22).is_some_and(|height| height.cast_signed() < 0)
}

fn long(head: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?))
}

fn short(head: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?)))
}

/// The headers of a file, with the image data right after them.
struct Headers {
    bytes: Vec<u8>,
    /// Does the header give its sizes in two bytes each?
    core: bool,
    top_down: bool,
}

impl Headers {
    fn of(head: &[u8]) -> Self {
        let core = long(head, 14) == Some(12);
        let top_down = is_top_down(head);
        let mut bytes: Vec<u8> = head.iter().copied().take(HEADERS).collect();
        bytes.resize(HEADERS, 0);
        put(&mut bytes, 10, &(HEADERS as u32).to_le_bytes());
        Self { bytes, core, top_down }
    }

    /// Those of an image of `rows` rows.
    fn with_rows(&self, rows: u32) -> Vec<u8> {
        let mut head = self.bytes.clone();
        let height = rows.to_le_bytes();
        if self.core {
            put(&mut head, 20, &height[..2]);
        } else if self.top_down {
            put(&mut head, 22, &rows.cast_signed().wrapping_neg().to_le_bytes());
        } else {
            put(&mut head, 22, &height);
        }
        head
    }
}

/// The height that BMP file `file` gives, and its first bytes with the height set to one row. The
/// decoder reads the original headers, masks and palette. `None` for a height that isn't valid.
pub(super) fn one_row(file: Source<'_>) -> Option<(u32, Cursor<Vec<u8>>)> {
    let head = file.head();
    let mut bytes = head[..head.len().min(HEADERS)].to_vec();
    let height = if long(head, 14) == Some(12) {
        put(&mut bytes, 20, &1u16.to_le_bytes());
        short(head, 20)?
    } else {
        let height = long(head, 22)?.cast_signed();
        let one = if height < 0 { -1i32 } else { 1 };
        put(&mut bytes, 22, &one.to_le_bytes());
        height.checked_abs()?.cast_unsigned()
    };
    Some((height, Cursor::new(bytes)))
}

/// A BMP file whose rows are read a band at a time.
pub(super) struct Bands<'a> {
    file: Source<'a>,
    headers: Headers,
    /// The image data of each band, from the top of the image.
    parts: Vec<Part>,
}

impl<'a> Bands<'a> {
    /// Those of BMP file `file`, an image of `width` × `height` pixels whose headers the decoder read, in
    /// the parts `bands` from the top of the image.
    pub(super) fn new(file: Source<'a>, (width, height): (u32, u32), bands: &[Range<u32>]) -> Result<Self> {
        let head = file.head();
        let damaged = || err(BAD_DATA);
        let headers = Headers::of(head);
        let bits = short(head, if headers.core { 24 } else { 28 }).ok_or_else(damaged)?;
        let data = u64::from(long(head, 10).ok_or_else(damaged)?);
        // The rows of each band as the file counts them.
        let stored = |ys: &Range<u32>| if headers.top_down { ys.clone() } else { height - ys.end..height - ys.start };
        let parts = if is_run_length_encoded(head) {
            // These files are stored from the bottom.
            let firsts: Vec<u32> = bands.iter().rev().map(|ys| stored(ys).start).collect();
            let mut parts = run_length_parts(&mut Window::new(file), data, (width, height), bits == 4, &firsts)?;
            parts.reverse();
            parts
        } else {
            // Rows are padded to a multiple of four bytes.
            let row = (u64::from(bits) * u64::from(width)).div_ceil(32) * 4;
            let part = |rows: Range<u32>| Part { before: vec![], data: data + u64::from(rows.start) * row..data + u64::from(rows.end) * row };
            bands.iter().map(|ys| part(stored(ys))).collect()
        };
        Ok(Self { file, headers, parts })
    }

    /// Band `n`, `rows` rows high, as a BMP file of its own.
    pub(super) fn file(&self, n: usize, rows: u32) -> Result<BandFile<'a>> {
        let part = self.parts.get(n).ok_or_else(|| err(BAD_DATA))?;
        let mut head = self.headers.with_rows(rows);
        head.extend(&part.before);
        Ok(BandFile { file: self.file, head, data: part.data.clone(), at: 0 })
    }
}

/// Puts `bytes` at `at` in `head`, which reaches past them.
fn put(head: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(slot) = head.get_mut(at..at + bytes.len()) {
        slot.copy_from_slice(bytes);
    }
}

/// The run-length encoded image data from `at` on in the bands whose first rows, in the order of the file,
/// are `firsts`. `four` is whether a pixel has four bits.
///
/// The data is a series of two-byte codes. A first byte above 0 repeats a color that many times. After a 0,
/// the second byte ends the row (0) or the image (1), goes on by the two bytes after it to the right and to
/// later rows (2), or counts the pixels that follow, padded to an even number of bytes. A code that goes to
/// a later band is replaced by codes in that band that go to the same pixel from its start.
fn run_length_parts(bytes: &mut Window<'_>, mut at: u64, (width, height): (u32, u32), four: bool, firsts: &[u32]) -> Result<Vec<Part>> {
    let mut parts: Vec<Part> = Vec::new();
    let mut open = Part { before: vec![], data: at..at };
    let (mut row, mut x) = (0, 0u64);
    let width = u64::from(width);
    for codes in 0u64.. {
        if row >= height {
            break;
        }
        if codes.is_multiple_of(1 << 16) {
            cancel::check()?;
        }
        let start = at;
        let code: [u8; 2] = bytes.array(at)?.ok_or_else(|| err(TRUNCATED))?;
        at += 2;
        // How many rows the code goes on, and where the data of a band that it leaves ends.
        let (down, end) = match code {
            [0, 0] => {
                x = 0;
                (1, at)
            }
            END => break,
            [0, 2] => {
                let [right, down] = bytes.array(at)?.ok_or_else(|| err(TRUNCATED))?;
                at += 2;
                x += u64::from(right);
                if ((right != 0 || down != 0) && x > width) || u32::from(down) >= height - row {
                    return Err(err(BAD_DATA));
                }
                (u32::from(down), start)
            }
            [0, n] => {
                let len = if four { u64::from(n).div_ceil(2) } else { u64::from(n) };
                at += len.next_multiple_of(2);
                x += u64::from(n);
                if x > width {
                    return Err(err(BAD_DATA));
                }
                (0, start)
            }
            [n, _] => {
                x += u64::from(n);
                // The decoder clips repeated 8-bit runs to the row.
                if four && x > width {
                    return Err(err(BAD_DATA));
                }
                (0, start)
            }
        };
        if down == 0 {
            continue;
        }
        row += down;
        while let Some(first) = firsts.get(parts.len() + 1).copied().filter(|first| *first <= row) {
            open.data.end = end.max(open.data.start);
            let past = firsts.get(parts.len() + 2).is_some_and(|next| *next <= row);
            // A code can go past all of a band.
            let before = if past { vec![] } else { go_to(x, row - first) };
            parts.push(std::mem::replace(&mut open, Part { before, data: at..at }));
        }
    }
    open.data.end = at.max(open.data.start);
    parts.push(open);
    parts.resize(firsts.len(), Part::default());
    Ok(parts)
}

/// The codes that go from the start of a band to pixel `x` of its row `row`.
fn go_to(x: u64, row: u32) -> Vec<u8> {
    let steps = |total: u64| (0..total.div_ceil(255)).map(move |i| (total - i * 255).min(255) as u8);
    let mut codes: Vec<u8> = steps(x).flat_map(|right| [0, 2, right, 0]).collect();
    codes.extend(steps(u64::from(row)).flat_map(|down| [0, 2, 0, down]));
    codes
}

/// A band of a BMP file as a file of its own: its headers and codes, its part of the file's image data, and
/// the code that ends run-length encoded data.
pub(super) struct BandFile<'a> {
    file: Source<'a>,
    head: Vec<u8>,
    data: Range<u64>,
    at: u64,
}

impl Read for BandFile<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let head = self.head.len() as u64;
        let len = self.data.end - self.data.start;
        let n = if self.at < head {
            self.head.get(self.at as usize..).unwrap_or_default().read(out)?
        } else if self.at < head + len {
            let past = self.at - head;
            let most = usize::try_from(len - past).unwrap_or(usize::MAX).min(out.len());
            // Nothing when the file ends before the band does.
            self.file.reader(self.data.start + past).read(out.get_mut(..most).unwrap_or_default())?
        } else {
            let past = usize::try_from(self.at - head - len).unwrap_or(usize::MAX);
            END.get(past..).unwrap_or_default().read(out)?
        };
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for BandFile<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.head.len() as u64 + (self.data.end - self.data.start) + END.len() as u64;
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => len.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}
