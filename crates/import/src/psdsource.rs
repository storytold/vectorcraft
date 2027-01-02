//! A PSD or PSB file as its readers take it: in memory, or on disk and read in parts.
//!
//! The header, the palette and the image resources that are read are held. The layer and mask information,
//! the data of each layer channel and the merged image are [`Part`]s of the file, read when they are
//! decoded.

use std::borrow::Cow;
use std::cell::RefCell;
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;

use vectorcraft_doc::cancel;
use vectorcraft_doc::cmyk::{TooLarge, copied, zeroed};
use vectorcraft_doc::source::{Chunks, Source, SourceError};

use super::psdread::{Header, TRUNCATED, header};

/// The bytes of a file on disk that a [`Scan`] of its structure reads at a time.
const STRUCTURE: u64 = 64 << 10;

/// The bytes of a file on disk that a [`Scan`] of image data reads at a time.
const SAMPLES: u64 = 1 << 20;

/// A PSD or PSB file with its header read. A clone shares the header.
#[derive(Clone)]
pub struct PsdSource<'a> {
    read: Rc<HeaderRead<'a>>,
}

struct HeaderRead<'a> {
    /// The header, or why it can't be read.
    header: Result<Header<'a>, String>,
    /// The size of the file.
    len: u64,
    fault: Fault,
}

/// Why the file stopped being readable: the first error that isn't about its contents or the memory
/// there is.
type Fault = Rc<RefCell<Option<SourceError>>>;

impl<'a> PsdSource<'a> {
    /// The header, with what stands before the layers. An error for another file and a damaged one.
    pub(super) fn header(&self) -> Result<&Header<'a>, String> {
        self.read.header.as_ref().map_err(Clone::clone)
    }

    /// The first error that a read of this file ended with when it was canceled, the file was changed
    /// or the system can't read it. What the readers gave is then incomplete, so a caller asks this
    /// before it uses their result or falls back to another one. The error is given once.
    pub fn check(&self) -> Result<(), SourceError> {
        self.read.fault.borrow_mut().take().map_or(Ok(()), Err)
    }

    /// Whether there is no read error waiting for [`Self::check`].
    pub(super) fn is_readable(&self) -> bool {
        self.read.fault.borrow().is_none()
    }

    /// [`vectorcraft_doc::raster_allowance`] of the file: the most memory decoding it may take.
    pub fn raster_allowance(&self) -> u64 {
        vectorcraft_doc::allowance_for_len(usize::try_from(self.bytes_of_pixels()).unwrap_or(usize::MAX))
    }

    /// The chunks of at most `limit` bytes of decoded pixels that data of the file's size can stand for:
    /// at least one, and one in the web app.
    pub(super) fn chunks(&self, limit: u64) -> Chunks {
        Chunks::of(vectorcraft_doc::most_decoded(self.bytes_of_pixels()), limit)
    }

    /// The size of the file, times the pixels that each byte of its samples holds.
    fn bytes_of_pixels(&self) -> u64 {
        let pixels_per_byte = if self.header().is_ok_and(|h| h.depth == 1) { 8 } else { 1 };
        self.read.len.saturating_mul(pixels_per_byte)
    }
}

impl<'a> From<Source<'a>> for PsdSource<'a> {
    fn from(source: Source<'a>) -> Self {
        let fault = Fault::default();
        let header = header(source.head(), &Part { source, at: 0, len: source.len(), fault: Rc::clone(&fault) });
        Self { read: Rc::new(HeaderRead { header, len: source.len(), fault }) }
    }
}

impl<'a> From<&Self> for PsdSource<'a> {
    fn from(file: &Self) -> Self {
        file.clone()
    }
}

impl<'a> From<&'a [u8]> for PsdSource<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Source::Borrowed(bytes).into()
    }
}

impl<'a, const N: usize> From<&'a [u8; N]> for PsdSource<'a> {
    fn from(bytes: &'a [u8; N]) -> Self {
        Source::Borrowed(bytes).into()
    }
}

impl<'a> From<&'a Vec<u8>> for PsdSource<'a> {
    fn from(bytes: &'a Vec<u8>) -> Self {
        Source::Borrowed(bytes).into()
    }
}

impl<'a> From<&'a Arc<Vec<u8>>> for PsdSource<'a> {
    fn from(bytes: &'a Arc<Vec<u8>>) -> Self {
        Source::Shared(bytes).into()
    }
}

/// A range of a file, which was in the file when it was opened.
#[derive(Clone)]
pub(super) struct Part<'a> {
    source: Source<'a>,
    at: u64,
    len: u64,
    fault: Fault,
}

impl<'a> Part<'a> {
    pub(super) fn len(&self) -> u64 {
        self.len
    }

    /// The `len` bytes at `at` of this part.
    pub(super) fn sub(&self, at: u64, len: u64) -> Result<Self, String> {
        at.checked_add(len).filter(|end| *end <= self.len).ok_or(TRUNCATED)?;
        Ok(Self { at: self.at + at, len, ..self.clone() })
    }

    /// Whether the file is on disk, so that its bytes are read when they are asked for.
    pub(super) fn is_on_disk(&self) -> bool {
        matches!(self.source, Source::File(_))
    }

    /// The bytes of a part of a file in memory; `None` for one on disk.
    fn in_memory(&self) -> Option<&'a [u8]> {
        if self.is_on_disk() {
            return None;
        }
        let range = usize::try_from(self.at).ok()?..usize::try_from(self.at + self.len).ok()?;
        self.source.head().get(range)
    }

    /// What to say of `e`. A lack of memory reads as that of the image decoders
    /// ([`super::psdread::no_memory`]). Any other error is kept for [`PsdSource::check`].
    fn failed(&self, e: SourceError) -> String {
        if matches!(e, SourceError::Memory) {
            return TooLarge::MESSAGE.into();
        }
        let message = e.to_string();
        self.fault.borrow_mut().get_or_insert(e);
        message
    }

    /// Its bytes, read when the file is on disk.
    pub(super) fn bytes(&self) -> Result<Cow<'a, [u8]>, String> {
        if let Some(bytes) = self.in_memory() {
            return Ok(Cow::Borrowed(bytes));
        }
        let read = self.source.read_at(self.at, self.len).and_then(|bytes| bytes.ok_or(SourceError::Changed));
        read.map(Cow::Owned).map_err(|e| self.failed(e))
    }

    /// Appends this part's bytes to `out`, reading them from disk when needed.
    pub(super) fn append_to(&self, out: &mut Vec<u8>) -> Result<(), String> {
        let len = usize::try_from(self.len).map_err(|_| self.failed(SourceError::Memory))?;
        out.try_reserve(len).map_err(|_| self.failed(SourceError::Memory))?;
        let start = out.len();
        out.resize(start + len, 0);
        if let Err(e) = self.source.reader(self.at).read_exact(&mut out[start..]) {
            out.truncate(start);
            return Err(self.failed(e.into()));
        }
        Ok(())
    }

    /// The number its first two bytes hold, and what follows them.
    pub(super) fn split_u16(&self) -> Result<(u16, Self), String> {
        let first = self.sub(0, 2)?.bytes()?;
        let first = first.first_chunk().copied().ok_or(TRUNCATED)?;
        Ok((u16::from_be_bytes(first), self.sub(2, self.len - 2)?))
    }

    /// A copy of its bytes in a buffer of their size.
    pub(super) fn samples(&self) -> Result<Vec<u8>, String> {
        self.check_cancel()?;
        if let Some(bytes) = self.in_memory() {
            return copied(bytes).map_err(|e| e.to_string());
        }
        let len = usize::try_from(self.len).map_err(|_| TooLarge::MESSAGE)?;
        let mut out = zeroed(len).map_err(|e| e.to_string())?;
        self.source.reader(self.at).read_exact(&mut out).map_err(|e| self.failed(e.into()))?;
        Ok(out)
    }

    /// Fills `out` with what the zlib stream in this part starts with.
    pub(super) fn inflate_into(&self, out: &mut [u8]) -> Result<(), String> {
        let mut reader = self.inflated();
        for out in out.chunks_mut(SAMPLES as usize) {
            self.check_cancel()?;
            reader.read_exact(out).map_err(|e| self.inflate_error(e))?;
        }
        Ok(())
    }

    /// An error once the current job is canceled, which is kept for [`PsdSource::check`].
    pub(super) fn check_cancel(&self) -> Result<(), String> {
        cancel::check().map_err(|e| self.failed(e.into()))
    }

    /// Checks for the end of the zlib stream with cancellable, bounded reads.
    pub(super) fn inflates_short_of(&self, wanted: u64) -> Result<bool, String> {
        let mut reader = self.inflated().take(wanted);
        let mut buffer = [0; 32 << 10];
        while reader.limit() > 0 {
            self.check_cancel()?;
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(true),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(true),
                Err(e) => return Err(self.inflate_error(e)),
            }
        }
        Ok(false)
    }

    /// What the zlib stream in this part gives.
    fn inflated(&self) -> Box<dyn Read + '_> {
        if let Some(bytes) = self.in_memory() {
            return Box::new(flate2::read::ZlibDecoder::new(bytes));
        }
        let buffer = vec![0; usize::try_from(self.len.min(SAMPLES)).unwrap_or_default()];
        Box::new(flate2::read::ZlibDecoder::new_with_buf(self.source.reader(self.at).take(self.len), buffer))
    }

    /// The text of an error of [`Self::inflated`].
    fn inflate_error(&self, e: std::io::Error) -> String {
        match e.downcast::<SourceError>() {
            Ok(e) => self.failed(e),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => TRUNCATED.into(),
            Err(e) => format!("the PSD file's image data can't be read: {e}"),
        }
    }

    /// Its bytes in order, for the structure of the file.
    pub(super) fn scan(&self) -> Scan<'a> {
        self.scan_by(STRUCTURE)
    }

    /// Its bytes in order, for image data.
    pub(super) fn scan_samples(&self) -> Scan<'a> {
        self.scan_by(SAMPLES)
    }

    fn scan_by(&self, step: u64) -> Scan<'a> {
        let window = self.in_memory().map_or_else(|| Cow::Owned(vec![]), Cow::Borrowed);
        Scan { part: self.clone(), at: 0, window, start: 0, step }
    }
}

impl<'a> From<&'a [u8]> for Part<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self { source: Source::Borrowed(bytes), at: 0, len: bytes.len() as u64, fault: Fault::default() }
    }
}

/// Big-endian reads through a [`Part`], each checked against its end. Of a file on disk it holds the
/// bytes around the place it is at.
pub(super) struct Scan<'a> {
    part: Part<'a>,
    /// Where the next read starts in the part.
    at: u64,
    /// The bytes of the part from `start` on that are held.
    window: Cow<'a, [u8]>,
    start: u64,
    /// The bytes read at a time.
    step: u64,
}

impl<'a> Scan<'a> {
    fn left(&self) -> u64 {
        self.part.len.saturating_sub(self.at)
    }

    /// The next bytes, `n` at most, without moving past them.
    pub(super) fn peek(&mut self, n: usize) -> Result<&[u8], String> {
        let n = self.left().min(n as u64);
        if self.at < self.start || self.at + n > self.start + self.window.len() as u64 {
            let ahead = self.part.sub(self.at, self.left().min(n.max(self.step)))?;
            // The bytes held are given up before others are read.
            self.window = Cow::Borrowed(&[]);
            self.window = ahead.bytes()?;
            self.start = self.at;
        }
        // Both lie in the window, whose length is a `usize`.
        let from = (self.at - self.start) as usize;
        Ok(self.window.get(from..from + n as usize).unwrap_or_default())
    }

    pub(super) fn take(&mut self, n: usize) -> Result<&[u8], String> {
        self.take_start(n, n, |_| true)
    }

    /// Moves past the next `n` bytes, and gives and reads only the first of them: `most`, or as many as
    /// are read at a time when that is more. While these are not `enough`, twice as many are read.
    pub(super) fn take_start(&mut self, n: usize, most: usize, enough: impl Fn(&[u8]) -> bool) -> Result<&[u8], String> {
        if n as u64 > self.left() {
            return Err(TRUNCATED.into());
        }
        let mut given = n.min(most.max(self.step as usize));
        while given < n && !enough(self.peek(given)?) {
            given = n.min(given.saturating_mul(2));
        }
        self.peek(given)?;
        let from = (self.at - self.start) as usize;
        self.at += n as u64;
        Ok(self.window.get(from..from + given).ok_or(TRUNCATED)?)
    }

    /// [`Part::check_cancel`] of the part it reads.
    pub(super) fn check_cancel(&self) -> Result<(), String> {
        self.part.check_cancel()
    }

    /// Moves past `n` bytes, or to the end.
    pub(super) fn skip(&mut self, n: u64) {
        self.at += n.min(self.left());
    }

    /// The next `n` bytes as a part of their own, not read here.
    pub(super) fn part(&mut self, n: u64) -> Result<Part<'a>, String> {
        let part = self.part.sub(self.at, n)?;
        self.at += n;
        Ok(part)
    }

    /// What is left.
    pub(super) fn rest(&self) -> Part<'a> {
        Part { at: self.part.at + self.at, len: self.left(), ..self.part.clone() }
    }

    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.take(N)?.try_into().map_err(|_| TRUNCATED.to_string())
    }

    pub(super) fn u8(&mut self) -> Result<u8, String> {
        self.array::<1>().map(|[v]| v)
    }

    pub(super) fn u16(&mut self) -> Result<u16, String> {
        self.array().map(u16::from_be_bytes)
    }

    pub(super) fn u32(&mut self) -> Result<u32, String> {
        self.array().map(u32::from_be_bytes)
    }

    /// A section length: 4 bytes in a PSD, 8 in a PSB.
    pub(super) fn length(&mut self, psb: bool) -> Result<u64, String> {
        if psb { self.array().map(u64::from_be_bytes) } else { self.u32().map(u64::from) }
    }

    /// A section: its length, then that many bytes, not read here.
    pub(super) fn section(&mut self, psb: bool) -> Result<Part<'a>, String> {
        let n = self.length(psb)?;
        self.part(n)
    }
}
