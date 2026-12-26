//! The footnotes and endnotes of a Word 97-2003 document, read as \[MS-DOC\] describes the footnote
//! document (§2.3.2,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/f7e96a05-aad7-4acb-a06d-bfa430ac1fcc>)
//! and the endnote document (§2.3.5,
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/13659f75-6a69-4a5f-8e03-5f9bced90faa>).
//!
//! - The footnotes' text follows the main text in the pieces, `ccpFtn` characters long, and the
//!   endnotes' follows the comments', `ccpEdn` long. The PlcffndTxt (§2.8.20) and the PlcfendTxt
//!   (§2.8.17) give each note its characters.
//! - The PlcffndRef (§2.8.19) and the PlcfendRef (§2.8.16) give each note, in the same order, the
//!   place of its reference in the main text, and whether the note is numbered automatically. The
//!   reference of such a note is a U+0002, and so is the place of its number in its own text. The
//!   mark of any other note is part of the text in both places; a mark that is a symbol
//!   (`sprmCSymbol`) is placed as symbols are anywhere.
//! - The numbers have the format, the starting number and the restarts the document gives them
//!   ([`super::numbers`]). Only the notes whose references are placed are counted, also a note whose
//!   own text is blank or hidden, which is VectorCraft's own rule.

use vectorcraft_doc::text::NumberStyle;

use super::super::stories::NOTE_NAMES;
use super::boxes::{clipped, entries};
use super::numbers::{Numbering, Rule};
use super::{Char, Fib, Piece, Result, main_text, text, too_long, u16_at, u32_at};

/// The FibRgFcLcb97 pairs of the footnotes' and the endnotes' references and text.
const PLCS: [(usize, usize); 2] = [(2, 3), (46, 47)];
/// The first three numbers of the kinds in the style that replaces a format VectorCraft doesn't have.
const REPLACEMENTS: [&str; 2] = ["1, 2, 3", "i, ii, iii"];
/// The sizes of a CP and of an aFtnIdx or aEndIdx.
const CP: usize = 4;
const INDEX: usize = 2;

/// A footnote or an endnote in the text to place.
pub(super) struct Note {
    /// Where its text starts; it ends where the next note or the text does.
    pub(super) at: usize,
    /// Where its reference is in the main text.
    reference: usize,
    /// It is numbered automatically (else its mark is text).
    automatic: bool,
    /// How the notes of its section are numbered.
    rule: Rule,
    /// Its reference has been read, in text that is placed.
    pub(super) shown: bool,
    /// Its reference is in a cell that a merged cell covers.
    pub(super) covered: bool,
    /// The automatic number its reference was given.
    number: Option<String>,
}

/// The notes of one kind, in the order of their references.
#[derive(Default)]
pub(super) struct Notes {
    list: Vec<Note>,
    /// The note whose reference is the next one of the main text.
    next: usize,
    /// How many automatic numbers have been given to the notes counted from section `from`.
    count: u32,
    from: usize,
    /// The last automatic number given, and its style.
    last: Option<(u32, NumberStyle)>,
    /// An automatic number doesn't follow the one before it.
    broken: bool,
    /// Notes were numbered in place of a format VectorCraft doesn't have, and by section where the
    /// numbers restart on each page.
    replaced: bool,
    paged: bool,
    /// The document has settings for the numbers that can't be read.
    unread: bool,
}

impl Notes {
    pub(super) fn len(&self) -> usize {
        self.list.len()
    }

    pub(super) fn get(&self, i: usize) -> Option<&Note> {
        self.list.get(i)
    }

    /// The first automatic number, when any has been given and each one follows the one before it.
    pub(super) fn numbered_from(&self) -> Option<&str> {
        self.list.iter().find_map(|n| n.number.as_deref()).filter(|_| !self.broken)
    }

    /// Gives a note numbered by `rule` its number, the next one.
    fn number_next(&mut self, rule: Rule) -> String {
        if self.from != rule.from {
            self.from = rule.from;
            self.count = 0;
        }
        let number = u32::from(rule.start) + self.count;
        self.count += 1;
        self.broken |= self.last.is_some_and(|(last, style)| (last + 1, style) != (number, rule.style));
        // Its page can hold an earlier note, of its section or of the one before.
        self.paged |= rule.paged && self.last.is_some();
        self.last = Some((number, rule.style));
        self.replaced |= rule.replaced;
        rule.style.format(number)
    }

    /// A warning for each way the numbers of the notes, of kind `kind`, differ from the document's.
    pub(super) fn number_warnings(&self, kind: usize) -> Vec<String> {
        let (Some(name), Some(numbers), Some(_)) = (NOTE_NAMES.get(kind), REPLACEMENTS.get(kind), self.last) else { return vec![] };
        let mut out = vec![];
        if self.replaced {
            out.push(format!("the Word document's {name} in a number format VectorCraft doesn't have were numbered {numbers}"));
        }
        if self.paged {
            out.push(format!("the Word document's {name} that restart their numbers on each page were numbered through each section instead"));
        }
        if self.unread {
            out.push(format!("the Word document's settings for the numbers of its {name} can't all be read, so its own numbers may be others"));
        }
        out
    }

    /// The automatic number of note `i`.
    pub(super) fn number(&self, i: usize) -> Option<&str> {
        self.list.get(i)?.number.as_deref()
    }
}

/// Marks the footnote and the endnote of `notes` whose reference is the character at `at` of the
/// main text as in a covered cell.
pub(super) fn cover(notes: &mut [Notes; 2], at: usize) {
    for kind in notes {
        let i = kind.list.partition_point(|n| n.reference < at);
        if let Some(note) = kind.list.get_mut(i).filter(|n| n.reference == at) {
            note.covered = true;
        }
    }
}

/// Marks the footnote and the endnote of `notes` whose reference is the character at `at` of the
/// main text as shown, unless a covered cell has it; the automatic number the reference is written
/// as. The characters are asked about in their order.
pub(super) fn refer(notes: &mut [Notes; 2], at: usize) -> Option<String> {
    let mut mark = None;
    for kind in notes {
        while kind.list.get(kind.next).is_some_and(|n| n.reference < at) {
            kind.next += 1;
        }
        let Some(note) = kind.list.get_mut(kind.next).filter(|n| n.reference == at && !n.covered) else { continue };
        note.shown = true;
        if !note.automatic {
            continue;
        }
        let rule = note.rule;
        let number = kind.number_next(rule);
        mark = mark.or_else(|| Some(number.clone()));
        if let Some(note) = kind.list.get_mut(kind.next) {
            note.number = Some(number);
        }
    }
    mark
}

/// Adds the text of the footnotes and then of the endnotes to `text`, whose first `main` characters
/// are the main text of the WordDocument stream `wd`, whose tables are in the stream `table`; the
/// notes of each kind. None, and no text of theirs, for a kind whose lists or text are damaged. The
/// characters of the notes are added to `stored`, which may be [`text::MAX_TEXT`]; it is checked
/// before the notes' text is read, and counts text that can't be read. `numbering` numbers them.
pub(super) fn append(
    (text, main): (&mut Vec<Char>, usize),
    (wd, table): (&[u8], &[u8]),
    pieces: &[Piece],
    fib: &Fib,
    numbering: &Numbering,
    stored: &mut usize,
    cmd: &str,
) -> Result<[Option<Notes>; 2]> {
    let mut out = [None, None];
    for (kind, slot) in out.iter_mut().enumerate() {
        let Some((start, len)) = story(kind, pieces, fib) else { continue };
        if len == 0 {
            *slot = Some(Notes::default());
            continue;
        }
        let listed = lists(kind, table, fib, cmd).and_then(|(refs, txt)| listed(text.get(..main)?, refs, txt, len));
        let Some(Listed { notes, starts, end }) = listed else { continue };
        *stored = stored.saturating_add(end as usize);
        if *stored > text::MAX_TEXT {
            return Err(too_long(cmd));
        }
        let Ok(chars) = main_text(wd, &clipped(pieces, &(start..start + end)), end, cmd) else { continue };
        let Some(places) = places(&chars, &starts) else { continue };
        let from = text.len();
        let note = |((reference, automatic, cp), at): ((usize, bool, u32), usize)| {
            let rule = numbering.rule(kind, cp)?;
            Some(Note { at: from + at, reference, automatic, rule, shown: false, covered: false, number: None })
        };
        let Some(list) = notes.into_iter().zip(places).map(note).collect::<Option<Vec<_>>>() else { continue };
        *slot = Some(Notes { list, unread: numbering.unread(kind), ..Notes::default() });
        text.extend(chars);
    }
    Ok(out)
}

/// Does a document of the main text `main`, whose tables are in the stream `table`, refer to a note
/// that is numbered automatically and that its lists and `pieces` give?
pub(super) fn numbered(main: &[Char], table: &[u8], pieces: &[Piece], fib: &Fib, cmd: &str) -> bool {
    (0..PLCS.len()).any(|kind| {
        let Some((_, len)) = story(kind, pieces, fib).filter(|s| s.1 > 0) else { return false };
        let listed = lists(kind, table, fib, cmd).and_then(|(refs, txt)| listed(main, refs, txt, len));
        listed.is_some_and(|l| l.notes.iter().any(|n| n.1))
    })
}

/// The CP the notes of `kind` (0: footnotes, 1: endnotes) start at and how many characters they
/// have; None when `pieces` don't hold them all.
fn story(kind: usize, pieces: &[Piece], fib: &Fib) -> Option<(u32, u32)> {
    let [footnotes, headers, comments, endnotes, ..] = fib.stories;
    let (before, len) = if kind == 0 { ([0; 3], footnotes) } else { ([footnotes, headers, comments], endnotes) };
    if len == 0 {
        return Some((0, 0));
    }
    let start = before.into_iter().try_fold(fib.ccp_text, u32::checked_add)?;
    let end = start.checked_add(len)?;
    pieces.last().is_some_and(|p| p.end >= end).then_some((start, len))
}

/// The lists of the notes of `kind`, of their references and of their text, in the stream `table`.
fn lists<'a>(kind: usize, table: &'a [u8], fib: &Fib, cmd: &str) -> Option<(&'a [u8], &'a [u8])> {
    let part = |index: usize| fib.part(table, index, cmd).ok().flatten();
    let &(refs, txt) = PLCS.get(kind)?;
    part(refs).zip(part(txt))
}

/// The notes the lists of one kind give.
struct Listed {
    /// Each one's reference's place in the main text, whether it is numbered automatically, and the
    /// CP of the reference.
    notes: Vec<(usize, bool, u32)>,
    /// The CPs their text starts at, and the one it ends at.
    starts: Vec<u32>,
    end: u32,
}

/// The notes the lists `refs` (PlcffndRef or PlcfendRef) and `txt` (PlcffndTxt or PlcfendTxt) give
/// a document of the main text `main`, whose notes of this kind are `len` characters long. None when
/// the lists are damaged.
fn listed(main: &[Char], refs: &[u8], txt: &[u8], len: u32) -> Option<Listed> {
    // Each note has a character of its own in the main text and in the story, so more notes than
    // either has characters are damaged, and nothing is kept for them.
    let n = entries(refs, INDEX).filter(|n| *n <= main.len().min(len as usize))?;
    // A CP for each note, the one the last note ends at, and one that is ignored.
    if txt.len() != CP * (n + 2) {
        return None;
    }
    let cps = |plc: &[u8]| (0..n).map(|i| u32_at(plc, CP * i)).collect::<Option<Vec<_>>>();
    let starts = cps(txt)?;
    let end = u32_at(txt, CP * n)?;
    // The notes cover the story's text, from its first character to its last or the one before.
    if starts.first() != Some(&0) || starts.last().is_none_or(|s| *s >= end) || end > len || end.saturating_add(1) < len {
        return None;
    }
    // Each note has text of its own. This is checked here because the notes of damaged lists are not
    // counted.
    if !starts.is_sorted_by(|a, b| a < b) {
        return None;
    }
    let mut notes = vec![];
    let references = cps(refs)?;
    for (i, (place, cp)) in places(main, &references)?.into_iter().zip(references).enumerate() {
        let automatic = u16_at(refs, CP * (n + 1) + INDEX * i)? != 0;
        if automatic && main.get(place)?.0 != '\u{2}' {
            return None;
        }
        notes.push((place, automatic, cp));
    }
    Some(Listed { notes, starts, end })
}

/// Where in `text` the characters at the character positions `cps` are; None when the positions
/// don't rise, or no character starts at one of them.
pub(super) fn places(text: &[Char], cps: &[u32]) -> Option<Vec<usize>> {
    let mut out = Vec::with_capacity(cps.len());
    let mut cp = 0u32;
    for (at, ch) in text.iter().enumerate() {
        match cps.get(out.len()) {
            Some(next) if *next == cp => out.push(at),
            Some(_) => {}
            None => break,
        }
        cp = cp.saturating_add(ch.0.len_utf16() as u32);
    }
    (out.len() == cps.len()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::super::{Chars, Reader, Sheet};
    use super::*;

    /// `n` automatically numbered notes of one kind, each referred to at the character of its index
    /// and numbered by the rule `rule` gives for it.
    fn notes(n: usize, rule: impl Fn(usize) -> Rule) -> Notes {
        let note = |i| Note { at: n, reference: i, automatic: true, rule: rule(i), shown: false, covered: false, number: None };
        Notes { list: (0..n).map(note).collect(), ..Notes::default() }
    }

    #[test]
    fn letters_and_roman_numerals_past_3999_are_digits_at_the_reference_and_in_the_note() {
        let rule = |_| Rule { style: NumberStyle::LowerRoman, replaced: false, start: 3999, paged: false, from: 0 };
        let mut notes = [Notes::default(), notes(2, rule)];
        let marks = [refer(&mut notes, 0), refer(&mut notes, 1)];
        assert_eq!(marks, [Some("mmmcmxcix".to_string()), Some("4000".to_string())]);
        assert_eq!([notes[1].number(0), notes[1].number(1)], [Some("mmmcmxcix"), Some("4000")]);
    }

    #[test]
    fn long_numbers_repeated_at_many_notes_count_toward_the_limit_on_text() {
        // Each note is the first of a section whose numbers restart at 3,978: the letter z 153 times.
        let most = text::MAX_TEXT / 153;
        let rule = |from| Rule { style: NumberStyle::LowerLetters, replaced: false, start: 3978, paged: false, from };
        let sheet = Sheet::default();
        let mut r = Reader::new(&sheet, &[], &[]);
        r.notes = [notes(most + 2, rule), Notes::default()];
        let refer = |r: &mut Reader, references: std::ops::Range<usize>| {
            for at in references {
                r.at = at;
                r.character('\u{2}', Chars::default(), false);
            }
            (r.len, r.full)
        };
        assert_eq!(refer(&mut r, 0..most), (153 * most, false));
        assert!(refer(&mut r, most..most + 1).1, "one more number is past the limit");
        // The notes referred to after it get no number.
        refer(&mut r, most + 1..most + 2);
        assert_eq!([most, most + 1].map(|i| r.notes[0].number(i).map(str::len)), [Some(153), None]);
    }
}
