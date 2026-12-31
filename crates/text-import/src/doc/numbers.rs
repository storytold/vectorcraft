//! How a Word 97-2003 document numbers its footnotes and endnotes.
//!
//! - In a document whose `nFib` (\[MS-DOC\] §2.5.14) is above 0x00D9, the section a note is referred
//!   to in gives the format of the number, the number the first note has and where the numbers
//!   restart ([`super::sections`]). In an older one the Dop gives them for the whole document
//!   (§2.7.2,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/f885b87a-15b3-460e-aecc-213bd17f960e>,
//!   and §2.7.4,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/2feeb178-f901-4151-bf5c-8496d5a0700b>).
//!   Without these, footnotes are numbered 1, 2, 3 and endnotes i, ii, iii through the document.
//! - The formats are the ones of the MSONFC (\[MS-OSHARED\] §2.2.1.3,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-oshared/57c8f7d4-1426-44e0-b58d-6fa1a5a81659>).
//!   Letters and roman numerals past 3,999 are digits ([`NumberStyle::format`]).
//! - These rules are VectorCraft's own, the first three with a warning: numbers in a format
//!   VectorCraft doesn't have are written 1, 2, 3 or i, ii, iii; numbers that restart on each page
//!   restart at each section, with the warning only when an earlier note can be on the page of a later
//!   one; settings that can't be read are the default ones, and restarts of the
//!   Dop are left out when the places of the sections can't be read; and a starting number of 0 in the
//!   Dop is 1. One of 0 in a section is 0, in digits in every format.

use vectorcraft_doc::text::NumberStyle;

use super::headers::DOP;
use super::sections::{self, Sections};
use super::{Fib, u16_at};

/// The numbers of footnotes (msonfcArabic) and of endnotes (msonfcLCRoman) in a document that says
/// nothing else, and the styles of formats VectorCraft doesn't have.
pub(super) const DEFAULTS: [Numbers; 2] =
    [Numbers { format: 0x00, start: 1, restart: Restart::Never }, Numbers { format: 0x02, start: 1, restart: Restart::Never }];
const STYLES: [NumberStyle; 2] = [NumberStyle::Arabic, NumberStyle::LowerRoman];
/// The last `nFib` of documents that take the numbers of their notes from the Dop.
const DOP_NFIB: u16 = 0x00D9;
/// Where the Dop has, for the footnotes and for the endnotes, the restarts with the starting number
/// (`rncFtn` and `nFtn`, `rncEdn` and `nEdn`), and the format (`nfcFtnRef`, `nfcEdnRef`).
const DOP_NUMBERS: [(usize, usize); 2] = [(2, 492), (52, 494)];

/// Where the numbers of notes restart (Rnc, §2.9.231).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Restart {
    Never,
    Section,
    Page,
}

impl Restart {
    pub(super) fn of(rnc: u8) -> Option<Self> {
        match rnc {
            0 => Some(Self::Never),
            1 => Some(Self::Section),
            2 => Some(Self::Page),
            _ => None,
        }
    }
}

/// How the notes of one kind are numbered.
#[derive(Clone, Copy)]
pub(super) struct Numbers {
    /// An MSONFC.
    pub(super) format: u16,
    /// The number of the first note, and of the first one after a restart.
    pub(super) start: u16,
    pub(super) restart: Restart,
}

/// The style that writes the format `nfc` (MSONFC); None for a format VectorCraft doesn't have.
pub(super) fn style(nfc: u16) -> Option<NumberStyle> {
    Some(match nfc {
        // decimal, decimalHalfWidth, and msonfcChnDbNum4, which is decimal too.
        0x00 | 0x0F | 0x28 => NumberStyle::Arabic,
        0x01 => NumberStyle::UpperRoman,
        0x02 => NumberStyle::LowerRoman,
        0x03 => NumberStyle::UpperLetters,
        0x04 => NumberStyle::LowerLetters,
        // decimalZero.
        0x16 => NumberStyle::TwoDigits,
        _ => return None,
    })
}

/// How the Dop `dop` numbers the footnotes and the endnotes; None when it is cut short.
fn dop_numbers(dop: &[u8]) -> Option<[Numbers; 2]> {
    let mut out = DEFAULTS;
    for (numbers, (start, format)) in out.iter_mut().zip(DOP_NUMBERS) {
        // The restarts are in the lowest two bits.
        let word = u16_at(dop, start)?;
        numbers.restart = Restart::of((word & 3) as u8).unwrap_or(numbers.restart);
        numbers.start = (word >> 2).max(1);
        numbers.format = u16_at(dop, format)?;
    }
    Some(out)
}

/// How the notes of one kind that are referred to in one section are numbered.
#[derive(Clone, Copy)]
pub(super) struct Rule {
    pub(super) style: NumberStyle,
    /// The document gives a format VectorCraft doesn't have.
    pub(super) replaced: bool,
    /// The number of the first note.
    pub(super) start: u16,
    /// The numbers restart on each page.
    pub(super) paged: bool,
    /// The section, and the last one up to it that is known to start a page ([`Sections::pages`]).
    pub(super) section: usize,
    pub(super) page: usize,
    /// The section the notes are counted from: this one, or the last one before it whose numbers
    /// restart.
    pub(super) from: usize,
}

/// The rules of the sections for the notes that are numbered in `default` when their format is one
/// VectorCraft doesn't have; `numbers` are the sections' own, each with its [`Rule::page`].
fn rules(default: NumberStyle, numbers: impl Iterator<Item = (Numbers, usize)>) -> Vec<Rule> {
    let mut from = 0;
    let rule = |(section, (n, page)): (usize, (Numbers, usize))| {
        if n.restart != Restart::Never {
            from = section;
        }
        let style = style(n.format);
        let paged = n.restart == Restart::Page;
        Rule { style: style.unwrap_or(default), replaced: style.is_none(), start: n.start, paged, section, page, from }
    };
    numbers.enumerate().map(rule).collect()
}

/// Do the sections of the document give the numbers of its notes, and not its Dop?
pub(super) fn by_section(fib: &Fib) -> bool {
    fib.nfib > DOP_NFIB
}

/// How the Dop of the document, whose tables are in the stream `table`, numbers the footnotes and the
/// endnotes; None when it can't be read.
fn document_numbers(table: &[u8], fib: &Fib, cmd: &str) -> Option<[Numbers; 2]> {
    fib.part(table, DOP, cmd).ok()?.map_or(Some(DEFAULTS), dop_numbers)
}

/// Does the Dop of a document that takes the numbers from it have notes of some kind restart on each
/// page?
pub(super) fn paged_by_document(table: &[u8], fib: &Fib, cmd: &str) -> bool {
    !by_section(fib) && document_numbers(table, fib, cmd).is_some_and(|kinds| kinds.iter().any(|n| n.restart == Restart::Page))
}

/// How a document numbers its notes.
pub(super) struct Numbering<'a> {
    /// The CPs its sections start at.
    starts: &'a [u32],
    /// The rules of the sections for the footnotes and for the endnotes.
    rules: [Vec<Rule>; 2],
    /// For each, whether settings of the document can't be read.
    unread: [bool; 2],
}

impl<'a> Numbering<'a> {
    /// The numbering of the document whose tables are in the stream `table` and whose sections are
    /// `sections`, when it has any that can be read.
    pub(super) fn of(table: &[u8], fib: &Fib, sections: Option<&'a Sections>, cmd: &str) -> Self {
        // The Dop's numbers, and whether they can't be read.
        let (dop, damaged) = if by_section(fib) {
            (None, false)
        } else {
            let numbers = document_numbers(table, fib, cmd);
            (Some(numbers.unwrap_or(DEFAULTS)), numbers.is_none())
        };
        let [footnotes, endnotes] = STYLES;
        // Where the sections start and each one's numbers, which only newer documents take from it, and
        // whether one lost some: the properties it lost can be the numbers of either kind.
        let known = sections.and_then(|s| {
            let starts = s.starts.as_deref()?;
            let (numbers, lost) = match (dop, &s.list) {
                (Some(numbers), _) => (vec![numbers; starts.len()], false),
                (None, list) => {
                    let list = list.as_ref()?;
                    (list.iter().map(|s| s.numbers).collect(), list.iter().any(|s| s.cut_short))
                }
            };
            Some((starts, numbers, s.pages(starts.len()), lost))
        });
        if let Some((starts, numbers, pages, lost)) = known {
            let placed = || numbers.iter().zip(pages.iter().copied());
            let rules = [rules(footnotes, placed().map(|([n, _], page)| (*n, page))), rules(endnotes, placed().map(|([_, n], page)| (*n, page)))];
            return Self { starts, rules, unread: [damaged || lost; 2] };
        }
        // The whole text is one section. The Dop's numbers need the sections only to restart.
        let numbers = dop.unwrap_or(DEFAULTS);
        let lost = sections::has_list(table, fib, cmd);
        let unread = numbers.map(|n| damaged || (lost && (dop.is_none() || n.restart != Restart::Never)));
        let [f, e] = numbers.map(|n| std::iter::once((n, 0)));
        Self { starts: &[], rules: [rules(footnotes, f), rules(endnotes, e)], unread }
    }

    /// The rule for the note of `kind` (0: a footnote, 1: an endnote) referred to at the main text's
    /// character position `cp`.
    pub(super) fn rule(&self, kind: usize, cp: u32) -> Option<Rule> {
        let section = self.starts.partition_point(|start| *start <= cp).saturating_sub(1);
        self.rules.get(kind)?.get(section).copied()
    }

    /// Whether the document has settings for the numbers of the notes of `kind` that can't be read.
    pub(super) fn unread(&self, kind: usize) -> bool {
        self.unread.get(kind) == Some(&true)
    }
}
