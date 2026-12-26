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
//!   (`sprmCSymbol`) is left out, as symbols are anywhere.
//! - Footnotes are numbered 1, 2, 3 and endnotes i, ii, iii through the whole document, counting
//!   the ones whose references are placed, also a note whose own text is blank or hidden. An endnote
//!   past 3,999 has its number in digits, as numbered lists have ([`note_number`]). Starting
//!   numbers, restarts at pages or sections and other number formats (section properties) are not
//!   read. This numbering is VectorCraft's own.

use super::super::stories::note_number;
use super::boxes::{clipped, entries};
use super::{Char, Fib, Piece, Result, main_text, text, too_long, u16_at, u32_at};

/// The FibRgFcLcb97 pairs of the footnotes' and the endnotes' references and text.
const PLCS: [(usize, usize); 2] = [(2, 3), (46, 47)];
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
    /// How many automatic numbers have been given.
    count: u32,
}

impl Notes {
    pub(super) fn len(&self) -> usize {
        self.list.len()
    }

    pub(super) fn get(&self, i: usize) -> Option<&Note> {
        self.list.get(i)
    }

    /// The first automatic number, when any has been given.
    pub(super) fn numbered_from(&self) -> Option<&str> {
        self.list.iter().find_map(|n| n.number.as_deref())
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
    for (index, kind) in notes.iter_mut().enumerate() {
        while kind.list.get(kind.next).is_some_and(|n| n.reference < at) {
            kind.next += 1;
        }
        let Some(note) = kind.list.get_mut(kind.next).filter(|n| n.reference == at && !n.covered) else { continue };
        note.shown = true;
        if note.automatic {
            kind.count += 1;
            note.number = Some(note_number(index, kind.count));
            mark = mark.or_else(|| note.number.clone());
        }
    }
    mark
}

/// Adds the text of the footnotes and then of the endnotes to `text`, whose first `main` characters
/// are the main text of the WordDocument stream `wd`, whose tables are in the stream `table`; the
/// notes of each kind. None, and no text of theirs, for a kind whose lists or text are damaged. The
/// characters of the notes are added to `stored`, which may be [`text::MAX_TEXT`]; it is checked
/// before the notes' text is read, and counts text that can't be read.
pub(super) fn append(
    text: &mut Vec<Char>,
    main: usize,
    (wd, table): (&[u8], &[u8]),
    pieces: &[Piece],
    fib: &Fib,
    stored: &mut usize,
    cmd: &str,
) -> Result<[Option<Notes>; 2]> {
    let [footnotes, headers, comments, endnotes, ..] = fib.stories;
    let start = [footnotes, headers, comments].into_iter().try_fold(fib.ccp_text, u32::checked_add);
    let mut out = [None, None];
    let stories = [(Some(fib.ccp_text), footnotes), (start, endnotes)];
    for ((slot, (start, len)), plcs) in out.iter_mut().zip(stories).zip(PLCS) {
        if len == 0 {
            *slot = Some(Notes::default());
            continue;
        }
        let part = |index: usize| fib.part(table, index, cmd).ok().flatten();
        let listed = part(plcs.0).zip(part(plcs.1)).and_then(|(refs, txt)| listed(text.get(..main)?, refs, txt, len));
        let Some(Listed { notes, starts, end }) = listed else { continue };
        // The pieces hold all of the story.
        let Some(cps) = start.and_then(|s| Some((s, s.checked_add(len)?))).filter(|(_, e)| pieces.last().is_some_and(|p| p.end >= *e)) else {
            continue;
        };
        *stored = stored.saturating_add(end as usize);
        if *stored > text::MAX_TEXT {
            return Err(too_long(cmd));
        }
        let Ok(chars) = main_text(wd, &clipped(pieces, &(cps.0..cps.0 + end)), end, cmd) else { continue };
        let Some(places) = places(&chars, &starts) else { continue };
        let from = text.len();
        let list = notes
            .into_iter()
            .zip(places)
            .map(|((reference, automatic), at)| Note { at: from + at, reference, automatic, shown: false, covered: false, number: None })
            .collect();
        *slot = Some(Notes { list, next: 0, count: 0 });
        text.extend(chars);
    }
    Ok(out)
}

/// The notes the lists of one kind give.
struct Listed {
    /// Each one's reference's place in the main text, and whether it is numbered automatically.
    notes: Vec<(usize, bool)>,
    /// The CPs their text starts at, and the one it ends at.
    starts: Vec<u32>,
    end: u32,
}

/// The notes the lists `refs` (PlcffndRef or PlcfendRef) and `txt` (PlcffndTxt or PlcfendTxt) give
/// a document of the main text `main`, whose notes of this kind are `len` characters long. None
/// when the lists are damaged.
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
    for (i, place) in places(main, &cps(refs)?)?.into_iter().enumerate() {
        let automatic = u16_at(refs, CP * (n + 1) + INDEX * i)? != 0;
        if automatic && main.get(place)?.0 != '\u{2}' {
            return None;
        }
        notes.push((place, automatic));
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
    use super::*;

    #[test]
    fn endnotes_past_3999_are_numbered_in_digits_at_the_reference_and_in_the_note() {
        let note = |reference| Note { at: 0, reference, automatic: true, shown: false, covered: false, number: None };
        let endnotes = Notes { list: vec![note(4), note(9)], next: 0, count: 3998 };
        let mut notes = [Notes::default(), endnotes];
        let marks = [refer(&mut notes, 4), refer(&mut notes, 9)];
        assert_eq!(marks, [Some("mmmcmxcix".to_string()), Some("4000".to_string())]);
        assert_eq!([notes[1].number(0), notes[1].number(1)], [Some("mmmcmxcix"), Some("4000")]);
    }
}
