//! The scanner: PostScript source into objects (numbers, names, strings, procedures), with the
//! position the program's own data (`currentfile`) is read from.
//!
//! Backed by `craft_ps::read::lex`.

use std::borrow::Cow;
use std::rc::Rc;

use craft_ps::read::lex::{LexError, Number, Token};
use vectorcraft_doc::source::SourceError;

use super::obj::{Obj, PsError, Res};
use crate::file::Parts;

pub(crate) use craft_ps::read::lex::{IMMEDIATE, hex_decode};

/// Where `needle` first starts in `hay` (uses `memmem` so large inputs stay linear-time).
pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    memchr::memmem::find(hay, needle)
}

/// The first end (`~>`) of ASCII85 data kept in comment lines in `hay`: the range from its `~` to
/// just past its `>`. Each line of such data starts with a `%`, so the end may be split across two
/// lines: `~` ends one line (LF, CR or CR LF) and the next starts with `%>`.
pub(crate) fn ascii85_end(hay: &[u8]) -> Option<std::ops::Range<usize>> {
    let mut from = 0;
    while let Some(at) = memchr::memchr(b'~', hay.get(from..)?).map(|i| i + from) {
        let rest = hay.get(at + 1..).unwrap_or_default();
        let eol = if rest.starts_with(b"\r\n") { 2 } else { usize::from(matches!(rest.first(), Some(b'\r' | b'\n'))) };
        let gt = match eol {
            0 => Some(0),
            _ => (rest.get(eol) == Some(&b'%')).then_some(eol + 1),
        };
        if let Some(gt) = gt.filter(|gt| rest.get(*gt) == Some(&b'>')) {
            return Some(at..at + gt + 2);
        }
        from = at + 1;
    }
    None
}

/// The bytes that must follow the end of data in what is held of the program. A shorter rest can hide
/// more of what ends the data (the last codes of a fax).
const PAST_DATA: usize = 64;

/// Scans a program that is in memory, or one that is read in order as it is scanned. Of the second
/// kind it holds the bytes it needs for the next object or the next data.
pub(crate) struct Lexer<'a> {
    /// The bytes held: all of a program in memory.
    held: Cow<'a, [u8]>,
    /// Where the next byte is in `held`.
    pos: usize,
    /// The whitespace that ended the last object is still unread.
    fresh: bool,
    /// The rest of the program, after `held`.
    more: Option<Parts<'a>>,
    /// Why the rest of the program couldn't be read.
    unread: Option<SourceError>,
    /// The last object read has immediately evaluated names (`//name`) in it, read as executable
    /// names starting with [`IMMEDIATE`] for the interpreter to replace by their values.
    pub immediate: bool,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a [u8]) -> Self {
        Self { held: Cow::Borrowed(src), pos: 0, fresh: false, more: None, unread: None, immediate: false }
    }

    /// A scanner of a program read in order.
    pub fn in_parts(program: Parts<'a>) -> Self {
        Self { more: Some(program), ..Self::new(&[]) }
    }

    /// Why the program couldn't be read to its end, if it couldn't. What was read of it is no program.
    pub fn take_unread(&mut self) -> Option<SourceError> {
        self.unread.take()
    }

    /// What is held of what is left to read: all of it for a program in memory.
    pub fn rest(&self) -> &[u8] {
        self.held.get(self.pos..).unwrap_or_default()
    }

    /// How many bytes are left to read.
    pub fn left(&self) -> usize {
        self.rest().len().saturating_add(self.more.as_ref().map_or(0, Parts::left))
    }

    /// Reads on, so that at least twice as much of what is left is held. `false` when all of it was.
    fn read_on(&mut self) -> bool {
        let Some(more) = self.more.as_mut().filter(|more| more.left() > 0) else { return false };
        let mut held = std::mem::take(&mut self.held).into_owned();
        held.drain(..self.pos.min(held.len()));
        self.pos = 0;
        let kept = held.len();
        let read = more.read_onto(&mut held, kept);
        self.held = held.into();
        if let Err(e) = read {
            self.unread = Some(e);
            self.more = None;
            return false;
        }
        true
    }

    /// What is held of what is left to read as data: after the whitespace that ended the last token (a
    /// CR LF pair counts as one).
    pub fn data(&mut self) -> &[u8] {
        if std::mem::take(&mut self.fresh) {
            while self.rest().len() < 2 && self.read_on() {}
            self.pos += match self.rest() {
                [b'\r', b'\n', ..] => 2,
                [b, ..] if craft_ps::read::lex::is_space(*b) => 1,
                _ => 0,
            };
        }
        self.rest()
    }

    /// How many bytes are left to read as data ([`Self::data`]).
    pub fn data_left(&mut self) -> usize {
        self.data();
        self.left()
    }

    /// What `read` gives for the data left. `read` gets as much of the data as is held, and gives where
    /// the data it read ends. It runs again on more of the data until it finds that end before the end
    /// of what is held, or all of the data is held. `None` is for data whose end it didn't find, and
    /// `Some(0)` for a result that more data doesn't change.
    pub fn read_data<T>(&mut self, mut read: impl FnMut(&[u8]) -> (T, Option<usize>)) -> T {
        loop {
            let data = self.data();
            let (found, end) = read(data);
            if end.is_some_and(|end| end.saturating_add(PAST_DATA) <= data.len()) || self.all_held() {
                return found;
            }
            // Freed before more is read.
            drop(found);
            if !self.read_on() {
                return read(self.data()).0;
            }
        }
    }

    /// Whether all of what is left to read is held.
    fn all_held(&self) -> bool {
        self.more.as_ref().is_none_or(|more| more.left() == 0)
    }

    /// Reads up to `n` bytes of data.
    pub fn take(&mut self, n: usize) -> Vec<u8> {
        while self.data().len() < n && self.read_on() {}
        let data = self.rest();
        let data = data.get(..n).unwrap_or(data).to_vec();
        self.advance(data.len());
        data
    }

    /// Skip `n` bytes (the data a filter or `readstring` took).
    pub fn advance(&mut self, n: usize) {
        self.fresh = false;
        let here = n.min(self.rest().len());
        self.pos += here;
        if let Some(more) = &mut self.more {
            more.skip(n - here);
        }
    }

    /// The next object at the top level (`None` at the end of the file).
    pub fn next(&mut self) -> Res<Option<Obj>> {
        // Objects are short: with half a step held, most are read once.
        if self.more.as_ref().is_some_and(|more| self.rest().len() < more.step / 2) {
            self.read_on();
        }
        loop {
            let (read, left, immediate, whole) = {
                let held = self.rest();
                let mut lex = craft_ps::read::lex::Lexer::new(held);
                let read = lex.next();
                let rest = lex.rest();
                // An object that the held bytes end with can go on after them, as can one that is cut short.
                let whole = match &read {
                    Ok(Some(_)) => !rest.is_empty(),
                    Ok(None) => false,
                    Err(LexError::Syntax(what)) => !cut_short(what, held.get(..held.len() - rest.len()).unwrap_or_default(), rest),
                    Err(LexError::Limit(_)) => true,
                };
                (read, rest.len(), lex.immediate, whole)
            };
            if !whole && !self.all_held() {
                if matches!(read, Ok(None)) {
                    let comment = self.rest().rsplit(|b| matches!(b, b'\n' | b'\r')).next().is_some_and(|line| line.contains(&b'%'));
                    self.pos = self.held.len();
                    // Keep one byte as a comment marker when the last comment continues.
                    if comment
                        && let Cow::Owned(held) = &mut self.held
                        && let Some(last) = held.last_mut()
                    {
                        *last = b'%';
                        self.pos -= 1;
                    }
                }
                if self.read_on() {
                    continue;
                }
            }
            if self.unread.is_some() {
                if matches!(read, Ok(None)) {
                    self.pos = self.held.len();
                }
                return Err(PsError::Limit("the file can't be read"));
            }
            self.pos = self.held.len().saturating_sub(left);
            self.immediate = immediate;
            self.fresh |= read.is_ok();
            return read.map(|opt| opt.map(into_obj)).map_err(into_err);
        }
    }
}

/// Whether the syntax error `what` can come from an object that goes on after what is held of the
/// program: `read` up to the error and `rest` after it. The other errors stay, whatever follows.
fn cut_short(what: &str, read: &[u8], rest: &[u8]) -> bool {
    match what {
        "}" | ")" => false,
        ">" => rest.is_empty(),
        "<" => !rest.contains(&b'>'),
        // The scanner is past the end of a string that doesn't decode, and at the start of one without
        // an end.
        "<~" => read.ends_with(b"<~"),
        _ => true,
    }
}

fn into_err(err: LexError) -> PsError {
    match err {
        LexError::Syntax(what) => PsError::Ps("syntaxerror", what),
        LexError::Limit(msg) => PsError::Limit(msg),
    }
}

fn into_obj(tok: Token) -> Obj {
    match tok {
        Token::Int(i) => Obj::Int(i),
        Token::Real(r) => Obj::Real(r),
        Token::Name(n) => Obj::Name(Rc::from(n.as_str())),
        Token::Exec(n) => Obj::Exec(Rc::from(n.as_str())),
        Token::Str(s) => Obj::string(s),
        Token::Proc(items) => Obj::proc(items.into_iter().map(into_obj).collect()),
    }
}

/// A number token (`12`, `-3.5`, `.5`, `1e-3`, `16#ff`), or `None`.
pub(crate) fn number(w: &str) -> Option<Obj> {
    match craft_ps::read::lex::number(w)? {
        Number::Int(i) => Some(Obj::Int(i)),
        Number::Real(r) => Some(Obj::Real(r)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radix_number_with_sign_after_hash_is_not_a_number() {
        assert!(number("16#+ff").is_none());
        assert!(number("16#-ff").is_none());
        assert!(matches!(number("16#ff"), Some(Obj::Int(255))));
    }

    /// The object that `text` starts with, before a million bytes more, read 100 bytes at a time, and the
    /// most bytes held for it.
    fn first_in_parts(text: &str) -> (Res<Option<Obj>>, usize) {
        let program = [text.as_bytes(), &b"0 pop\n".repeat(200_000)].concat();
        let file = crate::file::EpsFile::open(vectorcraft_doc::source::Source::Borrowed(&program)).unwrap();
        let mut parts = file.parts();
        parts.step = 100;
        let mut lex = Lexer::in_parts(parts);
        let first = lex.next();
        if matches!(first, Ok(Some(_))) {
            let mut whole = Lexer::new(&program);
            assert!(whole.next().unwrap().is_some());
            assert_eq!(lex.left(), whole.left());
        }
        (first, lex.held.len())
    }

    #[test]
    fn a_syntax_error_and_comments_do_not_hold_the_rest_of_the_program() {
        let comments = format!("%{}\n", "x".repeat(70)).repeat(1000);
        for text in [
            "} ",
            ") ",
            "> ",
            "<zz> ",
            "<~{{{{{~> ",
            "{ 1 } ",
            "( } ) ",
            &format!("{comments}7 "),
            &format!("{}7 ", comments.replace('\n', "\r")),
            &format!("%{}\n7 ", "x".repeat(99_999)),
        ] {
            let (first, held) = first_in_parts(text);
            assert!(held <= 400, "{held} bytes held for {}", text.get(..10).unwrap_or(text));
            let whole = Lexer::new(text.as_bytes()).next();
            assert_eq!(format!("{first:?}"), format!("{whole:?}"));
        }
        // These go on until something ends them.
        for (text, what) in [("(", "("), ("{ ", "{"), ("<", "<"), ("<~", "<~")] {
            let (first, held) = first_in_parts(text);
            assert!(matches!(first, Err(PsError::Ps("syntaxerror", found)) if found == what), "{text}");
            assert!(held > 1_000_000, "{held} bytes held for {text}");
        }
    }

    #[test]
    fn ascii85_end_is_found_on_one_line_or_split_across_two() {
        assert_eq!(ascii85_end(b"%ab~>\n"), Some(3..5));
        assert_eq!(ascii85_end(b"%ab~\n%>\n"), Some(3..7));
        assert_eq!(ascii85_end(b"%ab~\r\n%>\n"), Some(3..8));
        assert_eq!(ascii85_end(b"%ab~\r%>\n"), Some(3..7));
        // The first end counts, split or not.
        assert_eq!(ascii85_end(b"%a~\n%>%b~>"), Some(2..6));
        assert_eq!(ascii85_end(b"%a~x>%b~\n%>"), Some(7..11));
        // A `>` after a line break isn't the end without the line's `%`, nor after two breaks.
        assert_eq!(ascii85_end(b"%ab~\n>"), None);
        assert_eq!(ascii85_end(b"%ab~\n\n%>"), None);
        assert_eq!(ascii85_end(b"%ab~"), None);
        assert_eq!(ascii85_end(b"%ab~\n%"), None);
    }
}
