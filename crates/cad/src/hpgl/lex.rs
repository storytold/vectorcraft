//! The bytes of a plot file as the shared HP-GL lexer reads them; drawing interpretation remains
//! local. A file on disk goes through a window that moves along with the instructions, so a long
//! plot isn't held whole.
use std::borrow::Cow;
use std::io::Read as _;

use craft_plotter::hpgl::lex::Lexer as SharedLexer;
pub(super) use craft_plotter::hpgl::lex::{ETX, Pe, PeItem};
use vectorcraft_doc::source::{Source, SourceError, SourceReader};

/// Bytes a file on disk is read by.
const STEP: usize = 256 << 10;

/// More bytes than the shared lexer looks at past those it reads: it looks for the end of a device
/// control escape in the 80 bytes after it, and at the second letter of an instruction.
const LOOKAHEAD: usize = 128;

/// The shared lexer over a window of the file.
///
/// Between two parts of an instruction the shared lexer keeps no state but its place, so each part is
/// read by a new one at the start of what is unread. A part that ends close to the window's end is
/// read again with more of the file. What comes before an instruction (printer escapes and the raster
/// data they carry) is one part with its two letters: the shared lexer doesn't tell the printer
/// language between them. The window holds all of such a part, and never more than the file.
pub(super) struct Lexer<'a> {
    window: Cow<'a, [u8]>,
    /// How much of the window has been read.
    at: usize,
    /// The bytes of the file before the window.
    passed: u64,
    /// The bytes of the file after the window.
    rest: SourceReader<'a>,
    /// How many bytes `rest` has.
    left: u64,
    /// The fewest bytes taken from `rest` at a time, while it has them.
    step: usize,
    /// The place past which the skipped data of an instruction is not read on ([`Self::skip_until`]).
    until: u64,
    /// Why the file couldn't be read to its end.
    error: Option<SourceError>,
    /// The file holds HP RTL or PCL raster image data.
    pub(super) raster: bool,
}

impl<'a> Lexer<'a> {
    /// Borrows the complete input in memory and reads no additional bytes.
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        let rest = Source::Borrowed(&[]).reader(0);
        Self { window: Cow::Borrowed(bytes), at: 0, passed: 0, rest, left: 0, step: STEP, until: u64::MAX, error: None, raster: false }
    }

    /// From now on, an instruction whose data is skipped ends once the reader is past `place`, so that a
    /// check of the first instructions doesn't read a long one to its end.
    pub(super) fn skip_until(&mut self, place: u64) {
        self.until = place;
    }

    /// The instructions of `file`: in place when it is in memory, through a window when it is on disk.
    pub(super) fn of(file: Source<'a>) -> Self {
        match file {
            Source::File(_) => Self::in_steps(file, STEP),
            memory => Self::new(memory.head()),
        }
    }

    /// The instructions of `file`. The nonzero `step` is the fewest bytes read at a time while that many remain.
    pub(super) fn in_steps(file: Source<'a>, step: usize) -> Self {
        Self { rest: file.reader(0), left: file.len(), step, ..Self::new(&[]) }
    }

    /// Why the file couldn't be read to its end. The instructions end where the read failed.
    pub(super) fn take_error(&mut self) -> Option<SourceError> {
        self.error.take()
    }

    fn unread(&self) -> &[u8] {
        self.window.get(self.at..).unwrap_or_default()
    }

    /// Adds the next bytes of the file to the window, in place of those already read → whether the
    /// window changed. The window doubles while one part of an instruction needs more of it, so reading
    /// that part again takes time in proportion to its length.
    fn fill(&mut self) -> bool {
        if self.left == 0 {
            return false;
        }
        let window = self.window.to_mut();
        window.drain(..self.at);
        self.passed += self.at as u64;
        self.at = 0;
        let had = window.len();
        let more = usize::try_from(self.left).unwrap_or(usize::MAX).min(had.max(self.step));
        // Give back the spare room after reading a long part.
        window.shrink_to(had + more);
        let read = window.try_reserve_exact(more).map_err(|_| SourceError::Memory).and_then(|()| {
            window.resize(had + more, 0);
            self.rest.read_exact(window.get_mut(had..).unwrap_or_default()).map_err(SourceError::from)
        });
        if let Err(e) = read {
            window.clear();
            self.left = 0;
            self.error = Some(e);
        } else {
            self.left -= more as u64;
        }
        true
    }

    /// What `part` reads at the current byte.
    fn read<T>(&mut self, part: impl Fn(&mut SharedLexer<'_>) -> T) -> T {
        loop {
            let unread = self.unread();
            let mut shared = SharedLexer::new(unread);
            let value = part(&mut shared);
            let (used, raster) = (shared.pos(), shared.raster);
            let near_end = unread.len().saturating_sub(used) < LOOKAHEAD;
            if near_end && self.fill() {
                continue;
            }
            self.at += used;
            self.raster |= raster;
            return value;
        }
    }

    /// Skips matching bytes through the moving window, up to the first window that ends past
    /// [`Self::skip_until`]'s place.
    fn skip_while(&mut self, skip: impl Fn(u8) -> bool) {
        loop {
            if let Some(n) = self.unread().iter().position(|&c| !skip(c)) {
                self.at += n;
                return;
            }
            self.at = self.window.len();
            if self.pos() > self.until || !self.fill() {
                return;
            }
        }
    }

    /// Skips up to and including the next `end`, or to the end of the file.
    fn skip_past(&mut self, end: u8) {
        self.skip_while(|c| c != end);
        self.at += usize::from(!self.unread().is_empty());
    }

    /// Whether everything has been read.
    pub(super) fn done(&self) -> bool {
        self.left == 0 && self.unread().is_empty()
    }

    /// How many bytes have been read.
    pub(super) fn pos(&self) -> u64 {
        self.passed + self.at as u64
    }

    /// Whether [`Self::skip_until`]'s place ended a skip before the bytes it skips did.
    pub(super) fn is_cut(&self) -> bool {
        self.pos() > self.until && self.unread().is_empty() && self.left > 0
    }

    /// [`SharedLexer::op`]. `None` too where the skip before it [is cut](Self::is_cut).
    pub(super) fn op(&mut self, strict: bool) -> Option<[u8; 2]> {
        self.skip_while(|c| (c < 0x20 && c != 0x1b) || matches!(c, b' ' | b',' | b';'));
        if self.is_cut() {
            return None;
        }
        self.read(|lex| lex.op(strict))
    }

    /// [`SharedLexer::number`]. `None` too where the skip before it [is cut](Self::is_cut).
    pub(super) fn number(&mut self) -> Option<f64> {
        self.skip_while(|c| matches!(c, b' ' | b',' | b'\t' | b'\r' | b'\n' | 0));
        if self.is_cut() {
            return None;
        }
        self.read(|lex| lex.number())
    }

    /// [`SharedLexer::numbers`].
    pub(super) fn numbers(&mut self, out: &mut [f64]) -> usize {
        let mut n = 0;
        while let Some(v) = self.number() {
            if let Some(slot) = out.get_mut(n) {
                *slot = v;
            }
            n += 1;
        }
        n.min(out.len())
    }

    /// [`SharedLexer::params`].
    pub(super) fn params(&mut self) {
        self.params_have_numbers();
    }

    /// Skip parameters as the shared lexer does, recording whether any numbers were read.
    pub(super) fn params_have_numbers(&mut self) -> bool {
        let mut any = false;
        loop {
            while self.pos() <= self.until && self.number().is_some() {
                any = true;
            }
            if self.pos() > self.until || self.unread().first() != Some(&b'"') {
                return any;
            }
            self.quoted();
        }
    }

    /// [`SharedLexer::closed_params`], right after an instruction's mnemonic. They are read to their end, also
    /// past [`Self::skip_until`]'s place.
    pub(super) fn closed_params(&mut self) -> bool {
        let until = std::mem::replace(&mut self.until, u64::MAX);
        while self.number().is_some() {}
        self.until = until;
        self.at > 0 && self.window.get(self.at - 1) == Some(&b';')
    }

    /// [`SharedLexer::comment`].
    pub(super) fn comment(&mut self) -> bool {
        self.read(|lex| lex.comment())
    }

    /// [`SharedLexer::label`].
    pub(super) fn label(&mut self, terminator: u8) {
        self.skip_past(terminator);
    }

    /// [`SharedLexer::quoted`].
    pub(super) fn quoted(&mut self) -> bool {
        self.read(|lex| lex.quoted())
    }

    /// [`SharedLexer::char`].
    pub(super) fn char(&mut self) -> Option<u8> {
        self.read(|lex| lex.char())
    }

    /// [`SharedLexer::pe`].
    pub(super) fn pe(&mut self, state: &mut Pe) -> Option<PeItem> {
        let start = *state;
        let (item, end) = self.read(|lex| {
            let mut state = start;
            (lex.pe(&mut state), state)
        });
        *state = end;
        item
    }

    /// [`SharedLexer::skip_pe`].
    pub(super) fn skip_pe(&mut self) {
        self.skip_past(b';');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window stays short along an instruction of any length, whether its parts are read or skipped.
    #[test]
    fn a_long_instruction_is_read_through_a_short_window() {
        const STEP: usize = 1 << 10;
        let padding = b" \t\x01,;".repeat(20 * STEP);
        let encoded = [&b"PE"[..], &b"\xc1\xc3".repeat(50 * STEP), b";", &padding, b"PU;"].concat();
        let numbers = [&b"PD"[..], &b"12,34,".repeat(20 * STEP), b";", &padding, b"PU;"].concat();
        let padded = [&b"PD12"[..], &b" ,\t\r\n\0".repeat(20 * STEP), b"34;PU;"].concat();
        let decode: fn(&mut Lexer<'_>) = |lex| {
            let mut state = Pe::default();
            while lex.pe(&mut state).is_some() {}
        };
        for (bytes, play) in [
            (&encoded, decode),
            (&encoded, |lex| lex.skip_pe()),
            (&numbers, |lex| lex.params()),
            (&numbers, |lex| assert!(lex.closed_params())),
            (&padded, |lex| lex.params()),
        ] {
            let mut lex = Lexer::in_steps(Source::Borrowed(bytes), STEP);
            assert!(lex.op(true).is_some());
            play(&mut lex);
            assert!(lex.window.len() <= 2 * STEP, "{} bytes of {}", lex.window.len(), bytes.len());
            assert_eq!((lex.op(true), lex.pos()), (Some(*b"PU"), bytes.len() as u64 - 1));
            assert!(lex.window.len() <= 2 * STEP, "{} bytes of {}", lex.window.len(), bytes.len());
            lex.params();
            assert!(lex.done());
        }
    }

    #[test]
    fn the_window_gives_back_room_after_a_long_comment() {
        const STEP: usize = 1 << 10;
        let bytes = [&b"CO\""[..], &b"x".repeat(50 * STEP), b"\";PD", &b"12,34,".repeat(20 * STEP), b";"].concat();
        let mut lex = Lexer::in_steps(Source::Borrowed(&bytes), STEP);
        assert_eq!(lex.op(true), Some(*b"CO"));
        assert!(lex.comment());
        assert_eq!(lex.op(true), Some(*b"PD"));
        lex.params();
        assert!(lex.done());
        let capacity = match &lex.window {
            Cow::Owned(w) => w.capacity(),
            Cow::Borrowed(_) => panic!("expected an owned window"),
        };
        assert!(capacity <= 3 * STEP, "{capacity} bytes of {}", bytes.len());
    }
}
