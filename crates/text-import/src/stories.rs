//! What the readers of Word 97-2003 documents ([`super::doc`]) and RTF files ([`super::rtf`]) share
//! to place the stories of a document one after another: the numbers of footnotes and endnotes, and
//! where a story's text ends. The warning about placed notes ([`notes_placed`]) is also that of Word
//! documents in the newer format ([`super::docx`]).

use vectorcraft_doc::text::NumberStyle;

/// The names of the kinds of notes in warnings.
pub(super) const NOTE_NAMES: [&str; 2] = ["footnotes", "endnotes"];

/// The automatic number of the `nth` (from 1) note of `kind` (of [`NOTE_NAMES`]): 1, 2, 3 for
/// footnotes and i, ii, iii for endnotes.
pub(super) fn note_number(kind: usize, nth: u32) -> String {
    let style = if kind == 0 { NumberStyle::Arabic } else { NumberStyle::LowerRoman };
    style.format(nth)
}

/// The warning that the `notes` (one of [`NOTE_NAMES`]) of a Word document were placed after its text, with
/// the number of the `first` one when their numbers run on from it.
pub(super) fn notes_placed(notes: &str, first: Option<&str>) -> String {
    match first {
        Some(first) => format!("the Word document's {notes} were placed after its text, numbered from {first}"),
        None => format!("the Word document's {notes} were placed after its text"),
    }
}

/// The first of the paragraph breaks after a story's last text.
pub(super) struct Cut {
    /// Its run, and its byte in that run.
    pub(super) span: usize,
    pub(super) at: usize,
    /// How many breaks there are from it on.
    pub(super) breaks: usize,
}

/// Whether the story at the end of `spans`, runs of text whose paragraphs end with `\n`, is blank,
/// and where the blank paragraphs at its end start (a blank story's from its first break). The
/// story starts after the first `before` runs, of whose last it leaves out `used` bytes.
pub(super) fn story_end<C>(spans: &[(String, C)], before: usize, used: usize) -> (bool, Option<Cut>) {
    let mut cut = None;
    let mut breaks = 0;
    for (span, (text, _)) in spans.iter().enumerate().skip(before.saturating_sub(1)).rev() {
        let own = if span + 1 == before { used } else { 0 };
        for (at, c) in text.get(own..).unwrap_or_default().char_indices().rev() {
            if c == '\n' {
                breaks += 1;
                cut = Some(Cut { span, at: own + at, breaks });
            } else if !c.is_whitespace() {
                return (false, cut);
            }
        }
    }
    (true, cut)
}
