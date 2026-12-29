//! An EPS or PostScript file read through the shared [`Source`].
//!
//! The binary header, if the file has one, gives the ranges of the PostScript program and of the
//! previews. The program is read in order: once to find the data it carries ([`Marks`]), and once to
//! run it. A preview is read only when the program can't be shown.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::io::{self, BufRead, BufReader, Read};
use std::ops::Range;

use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, Source, SourceError, free_memory, need_memory};

use crate::{BEGIN_DATA, DOS_HEADER, DOS_MAGIC, END_DATA, NATIVE, dcs, ps};

/// Bytes of a program on disk read at a time.
const STEP: usize = 4 << 20;

/// Bytes of one step looked at again with the next: more than the longest mark and what is looked at
/// on either side of it.
const OVERLAP: usize = 64;

/// The bytes first read to look for a preview bitmap.
const HEADER_STEP: u64 = 256 << 10;

/// Largest native document [`EpsFile::native`] inflates (bytes) for each chunk of the program
/// ([`Chunks::of_art`]).
const MAX_NATIVE: u64 = 1 << 30;

#[cfg(not(test))]
const fn max_native() -> u64 {
    MAX_NATIVE
}

#[cfg(test)]
thread_local! {
    /// [`MAX_NATIVE`] on this thread, for a test to lower.
    static TEST_MAX_NATIVE: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_NATIVE) };
}

#[cfg(test)]
fn max_native() -> u64 {
    TEST_MAX_NATIVE.get()
}

const PRIVATE_DATA: &[u8] = b"%AI9_PrivateDataBegin";
const PRINTING_END: &[u8] = b"%AI9_PrintingDataEnd";
const LAYER: &[u8] = b"%AI5_BeginLayer";
const BITMAP: &[u8] = b"%%BeginPreview:";
const BITMAP_END: &[u8] = b"%%EndPreview";

/// Why an EPS or PostScript file can't be read.
#[derive(Debug)]
pub enum ReadError {
    /// Its bytes can't be read from the source, or the read was canceled.
    Source(SourceError),
    /// What it holds can't be read.
    File(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Source(e) => e.fmt(f),
            Self::File(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<SourceError> for ReadError {
    fn from(e: SourceError) -> Self {
        Self::Source(e)
    }
}

impl From<String> for ReadError {
    fn from(why: String) -> Self {
        Self::File(why)
    }
}

impl From<vectorcraft_doc::cancel::Cancelled> for ReadError {
    fn from(e: vectorcraft_doc::cancel::Cancelled) -> Self {
        Self::Source(e.into())
    }
}

/// The data a program carries besides what it draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    /// Where the first mark of a native document starts in the program.
    native: Option<u64>,
    /// It has the private data of an editing copy ([`crate::import`]).
    pub(crate) private: bool,
    /// It has layers in the legacy format.
    pub(crate) layers: bool,
    /// Where the line that starts an EPSI preview bitmap starts in the program.
    bitmap: Option<u64>,
    /// The private data follows the end of the printing program, as our EPS files have it.
    editable: bool,
}

impl Marks {
    /// Notes the marks in `part`, which starts `at` bytes into the program and is its `last` one or not.
    fn look(&mut self, part: &[u8], at: u64, last: bool) {
        self.native = self.native.or_else(|| {
            // Blanks can come before the name, as [`DataLines::find`] reads the line: as many as leave the
            // mark within what the next part starts with again.
            const MAX_BLANKS: usize = OVERLAP - BEGIN_DATA.len() - NATIVE.len();
            let names_native = |i: &usize| {
                let name = part.get(i + BEGIN_DATA.len()..).unwrap_or_default();
                let blanks = name.iter().take(MAX_BLANKS).take_while(|b| matches!(b, b' ' | b'\t' | b'\x0c')).count();
                name.get(blanks..).is_some_and(|name| name.starts_with(NATIVE.as_bytes()))
            };
            memchr::memmem::find_iter(part, BEGIN_DATA.as_bytes()).find(names_native).map(|i| at + i as u64)
        });
        self.layers = self.layers || memchr::memmem::find(part, LAYER).is_some();
        if self.bitmap.is_none() {
            // A line that starts `part` was in the part before it, except in the first.
            let starts = |i: &usize| i.checked_sub(1).map_or(at == 0, |i| matches!(part.get(i), Some(b'\n' | b'\r')));
            self.bitmap = memchr::memmem::find_iter(part, BITMAP).find(starts).map(|i| at + i as u64);
        }
        if self.editable {
            return;
        }
        for i in memchr::memmem::find_iter(part, PRIVATE_DATA) {
            self.private = true;
            let (before, after) = (part.get(..i).unwrap_or_default(), part.get(i + PRIVATE_DATA.len()..).unwrap_or_default());
            // The line may go on in the next part, which starts with it again.
            let whole = after.starts_with(b"\n") || after.starts_with(b"\r\n") || (last && matches!(after, b"" | b"\r"));
            let printing = line_end(before).and_then(|line| line.strip_suffix(PRINTING_END));
            self.editable |= whole && printing.is_some_and(|line| line.ends_with(b"\n") || (line.is_empty() && at == 0));
        }
    }
}

/// `text` without the line ending (LF or CR LF) it ends with; `None` without one.
fn line_end(text: &[u8]) -> Option<&[u8]> {
    let line = text.strip_suffix(b"\n")?;
    Some(line.strip_suffix(b"\r").unwrap_or(line))
}

/// An EPS or PostScript file whose sections are known.
#[derive(Debug)]
pub struct EpsFile<'a> {
    source: Source<'a>,
    program: Range<u64>,
    tiff: Option<Range<u64>>,
    metafile: Option<Range<u64>>,
    marks: OnceCell<Marks>,
}

impl<'a> EpsFile<'a> {
    /// The sections of the file `source`: its PostScript and previews behind a binary header, or the
    /// whole file as PostScript. A header that points outside the file is an error.
    pub fn open(source: Source<'a>) -> Result<Self, ReadError> {
        let len = source.len();
        let file = |program, tiff, metafile| Self { source, program, tiff, metafile, marks: OnceCell::new() };
        let head = source.head();
        if !head.starts_with(&DOS_MAGIC) {
            return Ok(file(0..len, None, None));
        }
        let outside = || ReadError::File("the file's preview header points outside the file".into());
        let head = head.get(..DOS_HEADER.min(head.len())).unwrap_or_default();
        let word = |at: usize| {
            let word = head.get(at..at + 4).and_then(|b| <[u8; 4]>::try_from(b).ok());
            word.map(|b| u64::from(u32::from_le_bytes(b))).ok_or_else(outside)
        };
        let part = |at: usize| {
            let (start, size) = (word(at)?, word(at + 4)?);
            if start + size <= len { Ok(start..start + size) } else { Err(outside()) }
        };
        // A preview with no offset or no length is absent.
        let preview = |at: usize| if word(at)? == 0 || word(at + 4)? == 0 { Ok(None) } else { part(at).map(Some) };
        let (program, metafile, tiff) = (part(4)?, preview(12)?, preview(20)?);
        Ok(file(program, tiff, metafile))
    }

    /// The bytes in `range`, which is in the file: those of a file in memory where they are.
    fn bytes(&self, range: &Range<u64>) -> Result<Cow<'a, [u8]>, SourceError> {
        match self.source {
            Source::File(_) => Ok(self.source.read_at(range.start, range.end - range.start)?.ok_or(SourceError::Changed)?.into()),
            memory => {
                let range = usize::try_from(range.start).ok().zip(usize::try_from(range.end).ok());
                range.and_then(|(from, to)| memory.head().get(from..to)).map(Cow::Borrowed).ok_or(SourceError::Changed)
            }
        }
    }

    /// The whole program.
    pub(crate) fn program(&self) -> Result<Cow<'a, [u8]>, SourceError> {
        self.bytes(&self.program)
    }

    /// Reads the program from disk to look for an editing copy.
    pub(crate) fn editing_program(&self) -> Result<Cow<'a, [u8]>, SourceError> {
        let len = self.program.end - self.program.start;
        if free_memory().is_some_and(|free| free < len.saturating_add(SPARE_MEMORY)) {
            return Err(SourceError::Memory);
        }
        self.program()
    }

    /// The program when it is in memory already.
    pub(crate) fn program_in_memory(&self) -> Result<Option<Cow<'a, [u8]>>, SourceError> {
        if matches!(self.source, Source::File(_)) { Ok(None) } else { self.program().map(Some) }
    }

    /// The program, to read in order.
    pub(crate) fn parts(&self) -> Parts<'a> {
        Parts { source: self.source, at: self.program.start, end: self.program.end, step: STEP }
    }

    /// The first `head` and the last `tail` bytes of the program, or all of it when it isn't longer or is
    /// in memory.
    pub(crate) fn ends(&self, head: usize, tail: usize) -> Result<Cow<'a, [u8]>, SourceError> {
        if let Some(program) = self.program_in_memory()? {
            return Ok(program);
        }
        let Range { start, end } = self.program;
        let (head, tail) = (head as u64, tail as u64);
        if end - start <= head + tail {
            return self.program();
        }
        let mut ends = self.bytes(&(start..start + head))?.into_owned();
        ends.extend_from_slice(&self.bytes(&(end - tail..end))?);
        Ok(ends.into())
    }

    /// The TIFF preview.
    pub(crate) fn tiff(&self) -> Result<Option<Cow<'a, [u8]>>, SourceError> {
        self.tiff.as_ref().map(|range| self.bytes(range)).transpose()
    }

    /// The Windows metafile preview.
    pub(crate) fn metafile(&self) -> Result<Option<Cow<'a, [u8]>>, SourceError> {
        self.metafile.as_ref().map(|range| self.bytes(range)).transpose()
    }

    /// What `decode` gives for the EPSI preview bitmap in the program's comments.
    pub(crate) fn with_bitmap<T>(&self, decode: impl Fn(&[u8]) -> Option<T>) -> Result<Option<T>, SourceError> {
        let Some(at) = self.marks()?.bitmap else { return Ok(None) };
        let Range { start, end } = self.program;
        let from = start + at;
        let mut len = if matches!(self.source, Source::File(_)) { HEADER_STEP.min(end - from) } else { end - from };
        loop {
            let text = self.bytes(&(from..from + len))?;
            let bitmap = decode(&text);
            if bitmap.is_some()
                || len == end - from
                || memchr::memmem::find(&text, BITMAP_END).is_some()
                || text
                    .split_inclusive(|b| matches!(b, b'\r' | b'\n'))
                    .skip(1)
                    .any(|line| matches!(line, [first, .., b'\r' | b'\n'] if *first != b'%'))
            {
                return Ok(bitmap);
            }
            len = (len * 2).min(end - from);
        }
    }

    /// Whether the header names the plates of a DCS file ([`dcs::read`]).
    pub fn is_dcs(&self) -> Result<bool, SourceError> {
        if let Some(program) = self.program_in_memory()? {
            return Ok(dcs::read(&program).is_some());
        }
        let Range { start, end } = self.program;
        let header = dcs::header(BufReader::new(self.source.reader(start).take(end - start))).map_err(SourceError::from)?;
        Ok(dcs::read(&header).is_some())
    }

    /// The data the program carries. The first call reads the program.
    pub(crate) fn marks(&self) -> Result<Marks, SourceError> {
        if let Some(marks) = self.marks.get() {
            return Ok(*marks);
        }
        let marks = match self.program_in_memory()? {
            Some(program) => {
                let mut marks = Marks::default();
                marks.look(&program, 0, true);
                marks
            }
            None => self.marks_by(STEP)?,
        };
        Ok(*self.marks.get_or_init(|| marks))
    }

    /// [`Self::marks`] of a program read `step` bytes at a time.
    fn marks_by(&self, step: usize) -> Result<Marks, SourceError> {
        let mut marks = Marks::default();
        // The bytes looked at, which start `at` bytes into the program.
        let (mut held, mut at) = (Vec::new(), 0u64);
        let mut from = self.program.start;
        loop {
            let to = from.saturating_add(step as u64).min(self.program.end);
            held.extend_from_slice(&self.bytes(&(from..to))?);
            from = to;
            let last = from == self.program.end;
            marks.look(&held, at, last);
            if last {
                return Ok(marks);
            }
            let past = held.len().saturating_sub(OVERLAP);
            held.drain(..past);
            at += past as u64;
        }
    }

    /// Whether the program carries a native document, readable or not.
    pub fn has_native(&self) -> Result<bool, SourceError> {
        Ok(self.marks()?.native.is_some())
    }

    /// Whether an EPS file we wrote carries an additional editing section after its printing program.
    pub fn has_editable_data(&self) -> Result<bool, SourceError> {
        Ok(self.marks()?.editable)
    }

    /// Decodes the native document as it is read. Returns `None` if it is absent, damaged or larger than
    /// [`MAX_NATIVE`] for each chunk of the native data's text. Returns [`SourceError::Memory`] when there
    /// is no memory for data beyond one chunk's limit.
    pub fn native(&self) -> Result<Option<Vec<u8>>, SourceError> {
        let Some(at) = self.marks()?.native else { return Ok(None) };
        // The byte before the mark tells whether the mark starts a line.
        let from = self.program.start + at.saturating_sub(1);
        let text = BufReader::new(self.source.reader(from).take(self.program.end - from));
        readable(inflated_section(text, Chunks::of_art(self.program.end - from)))
    }
}

/// What `read` gave, `None` for data that is damaged. A source that can't be read is an error.
fn readable(read: io::Result<Option<Vec<u8>>>) -> Result<Option<Vec<u8>>, SourceError> {
    match read {
        Err(e) if e.get_ref().is_some_and(|e| e.is::<SourceError>()) => Err(e.into()),
        read => Ok(read.ok().flatten()),
    }
}

/// The native document in the first data section [`NATIVE`] of `text`, a program of `chunks`.
fn inflated_section(text: impl BufRead, chunks: Chunks) -> io::Result<Option<Vec<u8>>> {
    let Some(lines) = DataLines::find(text, NATIVE)? else { return Ok(None) };
    let mut inflate = flate2::read::ZlibDecoder::new(craft_eps::ascii85::Decoder::new(lines, chunks.count(ps::MAX_ASCII85)));
    let (mut room, most) = (max_native(), chunks.most(max_native()));
    let mut out = Vec::new();
    loop {
        inflate.by_ref().take(room.saturating_sub(out.len() as u64)).read_to_end(&mut out)?;
        let mut more = [0];
        if (out.len() as u64) < room || inflate.read(&mut more)? == 0 {
            break;
        }
        if room >= most {
            return Ok(None);
        }
        room = most.min(room.saturating_add(room / 2).max(room + 1));
        need_memory(room).map_err(io::Error::other)?;
        let extra = usize::try_from(room).unwrap_or(usize::MAX).saturating_sub(out.len());
        out.try_reserve_exact(extra).map_err(|_| io::Error::other(SourceError::Memory))?;
        out.extend(more);
    }
    Ok(ended(inflate.into_inner())?.then_some(out))
}

/// The bytes of the first data section `name` of the program `ps`, when it has one that decodes.
pub(crate) fn section(ps: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut data = craft_eps::ascii85::Decoder::new(DataLines::find(ps, name).ok()??, ps::MAX_ASCII85);
    let mut out = Vec::new();
    data.read_to_end(&mut out).ok()?;
    ended(data).ok()?.then_some(out)
}

/// Whether the section that `data` reads is intact to the line that ends it.
fn ended<R: BufRead>(mut data: craft_eps::ascii85::Decoder<DataLines<R>>) -> io::Result<bool> {
    io::copy(&mut data, &mut io::sink())?;
    let mut lines = data.into_inner();
    io::copy(&mut lines, &mut io::sink())?;
    Ok(lines.ended)
}

/// How many bytes of `name`, which has no blanks, were read after `text` when `seen` of them were
/// before it. Blanks can be on both sides of the name. `None` when the text is not that name.
fn name_seen(name: &[u8], seen: usize, text: &[u8]) -> Option<usize> {
    text.iter().try_fold(seen, |seen, b| match name.get(seen) {
        Some(next) if next == b => Some(seen + 1),
        _ => (b.is_ascii_whitespace() && (seen == 0 || seen == name.len())).then_some(seen),
    })
}

/// The most bytes of a data section's line held at a time. A longer line is read in pieces.
const LINE_PIECE: usize = 64 << 10;

/// The ASCII85 text of a data section, without the `%` that starts each of its lines.
struct DataLines<R> {
    text: R,
    /// The piece of a line read last, at most [`LINE_PIECE`] bytes.
    line: Vec<u8>,
    /// Whether `line` starts a line of the text, and does not go on with one.
    starts: bool,
    /// Whether the line that `line` is a piece of goes on after it.
    goes_on: bool,
    /// The part of `line` still to read.
    left: Range<usize>,
    /// The line that ends the section was read.
    ended: bool,
}

impl<R: BufRead> DataLines<R> {
    /// The lines after the first line of `text` that starts the data section `name`.
    fn find(text: R, name: &str) -> io::Result<Option<Self>> {
        let mut lines = Self { text, line: Vec::new(), starts: false, goes_on: false, left: 0..0, ended: false };
        // How much of the name the line has so far. `None` in any other line.
        let mut named = None;
        while lines.next_piece()? {
            named = if lines.starts {
                lines.line.strip_prefix(BEGIN_DATA.as_bytes()).and_then(|rest| name_seen(name.as_bytes(), 0, rest))
            } else {
                named.and_then(|seen| name_seen(name.as_bytes(), seen, &lines.line))
            };
            if !lines.goes_on && named == Some(name.len()) {
                return Ok(Some(lines));
            }
        }
        Ok(None)
    }

    /// Reads the next line without its ending, or the next piece of a long one. `false` at the end of
    /// the text.
    fn next_piece(&mut self) -> io::Result<bool> {
        self.line.clear();
        self.starts = !self.goes_on;
        if self.text.by_ref().take(LINE_PIECE as u64).read_until(b'\n', &mut self.line)? == 0 {
            return Ok(false);
        }
        let len = line_end(&self.line).map(<[u8]>::len);
        self.goes_on = len.is_none();
        if let Some(len) = len {
            self.line.truncate(len);
        }
        Ok(true)
    }
}

impl<R: BufRead> BufRead for DataLines<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.left.is_empty() && !self.ended && self.next_piece()? {
            self.ended = self.starts && self.line.starts_with(END_DATA.as_bytes());
            let from = usize::from(self.starts && self.line.starts_with(b"%"));
            self.left = if self.ended { 0..0 } else { from..self.line.len() };
        }
        Ok(self.line.get(self.left.clone()).unwrap_or_default())
    }

    fn consume(&mut self, n: usize) {
        self.left.start = self.left.start.saturating_add(n).min(self.left.end);
    }
}

impl<R: BufRead> Read for DataLines<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(out)?;
        self.consume(n);
        Ok(n)
    }
}

/// A program that its scanner reads in order.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Parts<'a> {
    source: Source<'a>,
    /// Where the next bytes to read start.
    at: u64,
    end: u64,
    /// Bytes read at a time.
    pub step: usize,
}

impl Parts<'_> {
    /// The bytes not read yet.
    pub fn left(&self) -> usize {
        usize::try_from(self.end - self.at).unwrap_or(usize::MAX)
    }

    /// Goes past `n` bytes without reading them.
    pub fn skip(&mut self, n: usize) {
        self.at = self.at.saturating_add(n as u64).min(self.end);
    }

    /// Adds the next bytes to `held`, at least `most` of them if there are.
    pub fn read_onto(&mut self, held: &mut Vec<u8>, most: usize) -> Result<(), SourceError> {
        let len = (self.end - self.at).min(most.max(self.step) as u64);
        let read = self.source.read_at(self.at, len)?.ok_or(SourceError::Changed)?;
        held.try_reserve(read.len()).map_err(|_| SourceError::Memory)?;
        held.extend_from_slice(&read);
        self.at += len;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
