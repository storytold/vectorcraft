//! The lists of an RTF file: the number or bullet each paragraph of a list is placed with, read as
//! the sections "List Tables" and "Bullets and Numbering" of the Rich Text Format (RTF)
//! Specification 1.9.1 describe them.
//!
//! A file can give a paragraph's marker in three ways, and one of them is placed:
//! - `\lsN` names an entry of the list override table (`\listoverridetable`), whose list is in the
//!   list table (`\listtable`), and `\ilvlN` the level. The marker is counted and written from the
//!   level, and the text in `\listtext` is left out, as the specification asks of a reader that
//!   reads the tables, also when it says something else.
//! - Else `\pn`, the numbering of older files: a level of multilevel numbering (`\pnlvlN`, with the
//!   defaults of `\pnseclvlN`), whose numbers go on through the text between them as those of
//!   headings do, or simple numbering or a bullet (`\pnlvlbody`, `\pnlvlblt`), which starts again
//!   after a paragraph without either. Simple numberings with other formats, texts or starts count
//!   by themselves. The file doesn't say where a numbering starts again, so its text in `\pntext`
//!   decides: when a number isn't the one there, the numbering goes on from that one. So it is for
//!   the numbers in a table, which go down the columns. A text that isn't a number in the format
//!   of `\pn`, or whose format VectorCraft's lists don't have, is placed as it is and counts as the
//!   next number. One with other zeros before the number or letters in the other case is placed as it
//!   is too, and the numbering goes on from it. The text of a bullet that `\pn` gives no character is
//!   placed as it is.
//! - Else the text in `\listtext` or `\pntext` is placed as it is, also for a level of the list table
//!   without a `\leveltext`. It is not cut to [`MAX_MARKER`] bytes. Its hidden characters and
//!   line-end codes (`\'0a`, `\'0d`) are left out, and a tab in it is a space in a table and in a
//!   right-aligned or right-to-left paragraph.
//!
//! A list counts its paragraphs in the document's text, in the footnotes and in the endnotes by
//! themselves, so a note doesn't change the numbers after it, and the numbering of `\pn` is one of a
//! single note. The lists of a header or footer are its own, and the list tables are not read for it,
//! so that its markers are those of `\pn`, `\listtext` and `\pntext`.
//!
//! The markers of lists are counted, written and placed as those of a Word document are
//! ([`Lists`](docx::Lists)), and the same limits hold. A file with more than [`text::MAX_TEXT`]
//! bytes of markers for each chunk of it is refused. One whose list definitions are past the most that are kept is placed
//! without the ones after that, with a warning.

use std::collections::HashMap;
use std::rc::Rc;

use craft_rtf::TextDecoder;
use vectorcraft_doc::text::{LIST_LEVELS, NumberStyle};

use super::super::docx::{self, Format, Legal, Level, MAX_MARKER, ParaProps, RunProps, symbol_font};
use super::super::limits::past;
use super::{Chars, Dest, Justify, MAX_RUNS, MAX_TABLE, Para, Reader, Script, text};

/// The most bytes and characters read of a `\leveltext` group: its length and up to 255 UTF-16 code
/// units.
const MAX_LEVEL_TEXT: usize = 1024;

/// The control words of the `\pn` number formats that VectorCraft's lists don't have.
#[rustfmt::skip]
const OTHER_FORMATS: &[&str] = &[
    "pncard", "pnord", "pnordt", "pnbidia", "pnbidib", "pnaiu", "pnaiud", "pnaiueo", "pnaiueod", "pnchosung", "pncnum", "pndbnum",
    "pndbnumd", "pndbnumk", "pndbnuml", "pndbnumt", "pndecd", "pnganada", "pngbnum", "pngbnumd", "pngbnumk", "pngbnuml", "pniroha",
    "pnirohad", "pnzodiac", "pnzodiacd", "pnzodiacl",
];

/// A part of a marker's text as the file writes it, before the marker's font is known: a byte and
/// its code page, or a character.
#[derive(Clone, Copy, Debug)]
enum Unit {
    Byte(u8, u16),
    Char(char),
}

impl Unit {
    /// Its code, when it is a byte or one of the first 256 characters.
    fn code(self) -> Option<u8> {
        match self {
            Unit::Byte(b, _) => Some(b),
            Unit::Char(c) => u8::try_from(c).ok(),
        }
    }
}

/// The characters of `units`, their bytes read in code page `page`, else each in its own.
fn decoded(units: &[Unit], page: Option<u16>) -> String {
    let (mut decoder, mut out) = (TextDecoder::default(), String::new());
    for &unit in units {
        match unit {
            Unit::Byte(b, own) => {
                // A digit is no trail byte ([`Reader::byte`]).
                if b.is_ascii_digit() {
                    decoder.finish(&mut out);
                }
                decoder.byte(b, page.unwrap_or(own), &mut out);
            }
            Unit::Char(c) => decoder.char(c, &mut out),
        }
    }
    decoder.finish(&mut out);
    out
}

/// The part of the list destinations that a group is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Part {
    /// `\listtable` or `\listoverridetable`.
    Table,
    /// `\list`.
    List,
    /// `\listlevel`.
    Level,
    /// `\leveltext`.
    Text,
    /// `\listoverride`.
    Override,
    /// `\lfolevel`.
    Change,
    /// `\listtext` or `\pntext`: the marker written as text.
    Drawn,
    /// `\pn` or `\pnseclvl`.
    Pn,
    /// `\pntxtb`.
    Before,
    /// `\pntxta`.
    After,
}

/// What the marker of a list level needs that [`Level`] doesn't hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Usual,
    /// It is a picture bullet.
    Picture,
    /// The level has no `\leveltext`, so only the text in `\listtext` says what its marker is.
    Untold,
}

/// The kind of each level of a list.
type Kinds = [Kind; LIST_LEVELS];

/// The list being read.
#[derive(Default)]
struct ListDraft {
    id: i32,
    levels: Vec<Level>,
    kinds: Kinds,
}

/// The list level being read.
#[derive(Default)]
struct LevelDraft {
    /// `\levelnfc`, and `\levelnfcn`, which has priority over it.
    format: (Option<i32>, Option<i32>),
    /// `\leveljc`, and `\leveljcn`, which has priority over it.
    align: (Option<i32>, Option<i32>),
    /// What `\leveltext` holds: the length, the text and what follows it.
    text: Vec<Unit>,
    start: Option<i32>,
    follow: i32,
    legal: bool,
    no_restart: bool,
    picture: bool,
    left: Option<i32>,
    first: Option<i32>,
    run: RunProps,
}

impl LevelDraft {
    fn kind(&self) -> Kind {
        match self {
            // An empty text has its length, 0.
            LevelDraft { text, .. } if text.is_empty() => Kind::Untold,
            LevelDraft { picture: true, .. } => Kind::Picture,
            _ => Kind::Usual,
        }
    }
}

/// The list override being read.
#[derive(Default)]
struct OverrideDraft {
    list: i32,
    ls: i32,
    /// How many of its levels have been read.
    read: usize,
    starts: [Option<u32>; LIST_LEVELS],
    levels: Vec<Level>,
    /// The kind of each level it replaces.
    kinds: [Option<Kind>; LIST_LEVELS],
}

/// The level of a list override being read.
#[derive(Default)]
struct ChangeDraft {
    start: Option<i32>,
    starts: bool,
    formats: bool,
    /// Its own level.
    level: Option<(Level, Kind)>,
}

/// The numbering of a paragraph in an older file (`\pn`).
#[derive(Clone, Default)]
struct Pn {
    /// Simple numbering or a bullet, not a level of the multilevel numbering (`\pnlvlN`).
    simple: bool,
    /// The level, 0 to 8; simple numbering and bullets are at 0.
    index: usize,
    /// The level these are the defaults of (`\pnseclvl`).
    section: Option<usize>,
    /// The paragraph has no number, and the numbers go on after it (`\pnlvlcont`).
    skipped: bool,
    format: Option<Format>,
    /// Where the control word of a format [`Format::Other`] is in [`OTHER_FORMATS`].
    other: Option<usize>,
    start: Option<i32>,
    /// The texts before and after the number, or a bullet's text in the first; those that a
    /// paragraph takes from its section are shared, and [`FileLists::pns`] keeps none.
    before: Rc<Vec<Unit>>,
    after: Rc<Vec<Unit>>,
    /// The text of its level without the number of the level before, written once when its group
    /// ends ([`Reader::pn_text`]).
    text: Rc<str>,
    /// The number of the level before comes first (`\pnprev`).
    previous: bool,
    /// The numbers of a level of the multilevel numbering start again in each section
    /// (`\pnrestart`); None: when the section's defaults of the level say so.
    restarts: Option<bool>,
    right: bool,
    hangs: bool,
    indent: Option<i32>,
    run: RunProps,
}

impl Pn {
    /// Are the numbers of `other` this list's?
    fn goes_on(&self, other: &Pn) -> bool {
        let numbering = |pn: &Pn| {
            let format = pn.effective_format();
            (format, pn.other.filter(|_| format == Format::Other), pn.first_number(), pn.previous && pn.index > 0)
        };
        numbering(self) == numbering(other) && self.text == other.text
    }

    /// The format of its numbers, Arabic digits when the file gives none.
    fn effective_format(&self) -> Format {
        self.format.unwrap_or(Format::Number(NumberStyle::Arabic))
    }

    /// The number it starts at, 1 when the file gives none.
    fn first_number(&self) -> u32 {
        self.start.map_or(1, count_from)
    }

    /// The text of the list level this numbering is, as [`Level::text`] has it; `before` is the
    /// number of the level before, which comes first.
    fn level_text(&self, before: &str) -> String {
        text_built();
        // A bullet has no number before it.
        let before = if self.format == Some(Format::Bullet) { "" } else { before };
        format!("{before}{}", self.text)
    }

    /// The list level this numbering is, with text `text`.
    fn level(&self, text: String) -> Level {
        let left = self.indent.filter(|_| self.hangs).map(f64::from);
        Level {
            index: self.index,
            start: self.first_number(),
            format: self.effective_format(),
            text,
            suffix: "\t",
            right: self.right,
            para: ParaProps::indents(left, left.map(|v| -v)),
            run: self.run,
            ..Level::default()
        }
    }
}

/// A simple numbering of `\pn`.
struct Simple {
    pn: Pn,
    /// Where [`Self::pn`] is in [`FileLists::pns`].
    id: usize,
    /// The list instance that counts it.
    num: usize,
}

/// The numberings of `\pn` in the document's text or in a note.
#[derive(Default)]
pub(super) struct Older {
    /// The simple ones, at most [`LIST_LEVELS`]. The first [`Self::simple_used`] have had paragraphs
    /// since one without simple numbering.
    simple: Vec<Simple>,
    simple_used: usize,
    /// The list instance that counts the paragraphs with multilevel numbering, and its levels.
    level_list: Option<usize>,
    /// The number of the `\pn` that set those levels last; None: the section, or its levels, have
    /// changed since.
    level_id: Option<usize>,
    levels: [PnLevel; LIST_LEVELS],
}

/// A level of the multilevel numbering of `\pn`.
#[derive(Default)]
struct PnLevel {
    pn: Option<Pn>,
    /// The text of its number, which levels with `\pnprev` start with.
    number: String,
    /// The number of the level before has changed since this level was set.
    stale: bool,
    /// The section of the last paragraph at this level or after it ([`FileLists::section`]).
    section: usize,
    /// The defaults (`\pnseclvl`) of the last section with a paragraph at this level or after it.
    defaults: Option<Pn>,
}

/// The lists of the file and what the reader keeps to place their markers.
#[derive(Default)]
pub(super) struct FileLists {
    lists: docx::Lists,
    /// Counts the bytes of the `\pn` in covered table cells, so that those of the other paragraphs are
    /// kept as they are without them. It has no lists.
    covered: docx::Lists,
    /// The definition of each `\listid`, and the kinds of its levels.
    defined: HashMap<i32, (usize, Kinds)>,
    /// The list instance of each `\ls`, and the kinds of its levels.
    instances: HashMap<i32, (usize, Kinds)>,
    list: ListDraft,
    level: LevelDraft,
    list_override: OverrideDraft,
    change: ChangeDraft,
    pn: Pn,
    /// The defaults of each level of `\pn` in the section.
    sections: [Option<Pn>; LIST_LEVELS],
    /// The number of section breaks (`\sect`) before the text being read.
    section: usize,
    /// The `\pn` of paragraphs, which [`Para::pn`] numbers.
    pns: Vec<Pn>,
    older: Older,
    /// The font table's number and the name of each font of a marker or paragraph mark, and the
    /// place of each number there.
    font_numbers: Vec<i32>,
    font_names: Vec<String>,
    font_places: HashMap<i32, usize>,
    /// The color table's number of each color of a marker.
    colors: HashMap<[u8; 3], i32>,
    /// The bytes of the markers read so far, blank and hidden ones and those that a list draws
    /// included: of each one's level text, or of its own text where that is longer.
    marker_bytes: usize,
    /// They are more than [`text::MAX_TEXT`].
    pub(super) too_long: bool,
    /// A picture bullet was placed as its character.
    picture_bullets: bool,
}

impl FileLists {
    /// What the markers placed changed, and that lists were left out.
    pub(super) fn warnings(&self) -> Vec<String> {
        let mut warnings = self.lists.warnings("RTF file");
        if self.picture_bullets {
            warnings.push("the RTF file's picture bullets were left out, and the characters it has for them were placed".into());
        }
        warnings
    }

    /// A section break follows the paragraphs read so far.
    pub(super) fn end_section(&mut self) {
        self.section += 1;
        self.older.level_id = None;
    }

    /// A footnote starts. Gives the numberings of `\pn` of the text around it; the note has none yet.
    pub(super) fn start_note(&mut self) -> Older {
        self.lists.set_story(1);
        std::mem::take(&mut self.older)
    }

    /// The note being read is an endnote. The lists of endnotes, of footnotes and of the text count
    /// by themselves.
    pub(super) fn in_endnote(&mut self) {
        self.lists.set_story(2);
    }

    /// The note has ended, and the text's lists and `older`, its numberings of `\pn`, go on.
    pub(super) fn end_note(&mut self, older: Older) {
        self.lists.set_story(0);
        // The section, or its levels, can have changed.
        self.older = Older { level_id: None, ..older };
    }

    /// What the reader of a header or footer starts with: its markers are counted with those of the
    /// text.
    pub(super) fn for_header(&self) -> FileLists {
        FileLists { marker_bytes: self.marker_bytes, ..FileLists::default() }
    }

    /// Takes over what the header or footer that was read with `own` counted and changed.
    pub(super) fn end_header(&mut self, own: &FileLists) {
        self.lists.tell_of(&own.lists);
        self.picture_bullets |= own.picture_bullets;
        self.marker_bytes = own.marker_bytes;
        self.too_long |= own.too_long;
    }

    /// Adds `unit` to the text that part `part` holds.
    fn unit(&mut self, part: Part, unit: Unit) {
        let (text, most) = match part {
            Part::Text => (&mut self.level.text, MAX_LEVEL_TEXT),
            Part::Before => (Rc::make_mut(&mut self.pn.before), MAX_MARKER),
            Part::After => (Rc::make_mut(&mut self.pn.after), MAX_MARKER),
            Part::Table | Part::List | Part::Level | Part::Override | Part::Change | Part::Drawn | Part::Pn => return,
        };
        if text.len() < most {
            text.push(unit);
        }
    }

    /// The font table named font `number` `name`.
    pub(super) fn name_font(&mut self, number: i32, name: &str) {
        if let Some(n) = self.font_places.get(&number).and_then(|&i| self.font_names.get_mut(i)) {
            *n = name.to_string();
        }
    }
}

/// The line of text whose marker is still to be placed: the one being read, or the first one with
/// text of its paragraph.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Line {
    /// It has a character.
    pub(super) begun: bool,
    /// The paragraph being read has added one to it.
    added: bool,
    /// Where its first character is: the span and the byte in it.
    at: (usize, usize),
    /// The paragraph goes on after a line break: the place in [`super::Flow::paras`] of its first line
    /// with text, where [`Self::at`] is too.
    first: Option<usize>,
    /// The formatting of the paragraph with a marker that the line starts with, when a hidden
    /// paragraph mark joins it to the paragraph being read.
    joined: Option<Para>,
    /// The line starts with a paragraph without a marker, which a hidden paragraph mark joins to
    /// the paragraph being read.
    unmarked: bool,
    /// The kind of its marker's level and what the marker's text changed, for a marker that is shown
    /// only if the line has text when it ends.
    untold: Option<(Kind, docx::Changed)>,
}

impl Line {
    /// Whether a character or a note began the line at `at`, the end of the text: it has no text yet.
    pub(super) fn is_at(&self, at: (usize, usize)) -> bool {
        self.begun && self.at == at
    }

    /// The line's text starts at `at`.
    pub(super) fn start_at(&mut self, at: (usize, usize)) {
        self.at = at;
    }

    /// A note's number of `len` bytes was put at `(span, at)`, before the end of the text.
    pub(super) fn number_inserted(&mut self, (span, at): (usize, usize), len: usize) {
        if self.at.0 == span && self.at.1 > at {
            self.at.1 += len;
        }
    }
}

/// The list instance and level that count a paragraph.
#[derive(Clone, Copy)]
struct List {
    num: usize,
    level: usize,
    kind: Kind,
    /// It is the numbering of `\pn`, and the text in `\pntext` is its number or bullet.
    older: bool,
    /// It is a bullet of `\pn`.
    bullet: bool,
    /// Its numbers are in a format VectorCraft doesn't have.
    other: bool,
}

impl Reader {
    /// Reads control word `w` when it is part of a list destination or starts one; false: it is
    /// read like any other.
    pub(super) fn list_word(&mut self, w: &str, n: Option<i32>, starred: bool) -> bool {
        // Groups nested too deep share a destination.
        if self.overflow > 0 {
            return false;
        }
        let (on, v) = (n != Some(0), n.unwrap_or(0));
        let part = match self.group.dest {
            Dest::List(part) => Some(part),
            Dest::Body => None,
            Dest::Fonts | Dest::Colors | Dest::NestedRow | Dest::Skip => return false,
        };
        let opened = match (part, w) {
            (None, "listtable" | "listoverridetable") => Part::Table,
            (None, "listtext" | "pntext") if !starred => {
                if !self.covered() {
                    self.flow.drawn.clear();
                }
                if self.left_out() {
                    self.set_dest(Dest::Skip);
                    return true;
                }
                Part::Drawn
            }
            (None, "pn") => {
                self.lists.pn = Pn { simple: true, ..Pn::default() };
                Part::Pn
            }
            (None, "pnseclvl") => {
                let Some(index) = usize::try_from(v).ok().and_then(|v| v.checked_sub(1)).filter(|i| *i < LIST_LEVELS) else { return false };
                self.lists.pn = Pn { index, section: Some(index), ..Pn::default() };
                Part::Pn
            }
            (Some(Part::Table), "list") => {
                self.lists.list = ListDraft::default();
                Part::List
            }
            (Some(Part::Table), "listoverride") => {
                self.lists.list_override = OverrideDraft::default();
                Part::Override
            }
            (Some(Part::List | Part::Change), "listlevel") => {
                self.lists.level = LevelDraft::default();
                Part::Level
            }
            (Some(Part::Level), "leveltext") => {
                self.lists.level.text.clear();
                Part::Text
            }
            (Some(Part::Override), "lfolevel") => {
                self.lists.change = ChangeDraft::default();
                Part::Change
            }
            (Some(Part::Pn), "pntxtb") => {
                self.lists.pn.before = Rc::default();
                Part::Before
            }
            (Some(Part::Pn), "pntxta") => {
                self.lists.pn.after = Rc::default();
                Part::After
            }
            (Some(Part::List), "listid") => {
                self.lists.list.id = v;
                return true;
            }
            (Some(Part::Override), "listid") => {
                self.lists.list_override.list = v;
                return true;
            }
            (Some(Part::Override), "ls") => {
                self.lists.list_override.ls = v;
                return true;
            }
            (Some(Part::Change), "listoverridestartat") => {
                self.lists.change.starts = on;
                return true;
            }
            (Some(Part::Change), "listoverrideformat") => {
                self.lists.change.formats = on;
                return true;
            }
            (Some(Part::Change), "levelstartat") => {
                self.lists.change.start = Some(v);
                return true;
            }
            (Some(Part::Level), _) if !starred => return self.level_word(w, n),
            (Some(Part::Pn), _) if !starred => return self.pn_word(w, n),
            // The section's own defaults follow `\sectd`, which sets more than those.
            (None, "sectd") if self.note.is_none() => {
                self.lists.sections = Default::default();
                self.lists.older.level_id = None;
                return false;
            }
            _ => return false,
        };
        self.set_dest(Dest::List(opened));
        true
    }

    /// Reads control word `w` of a list level.
    fn level_word(&mut self, w: &str, n: Option<i32>) -> bool {
        let (on, v) = (n != Some(0), n.unwrap_or(0));
        let level = &mut self.lists.level;
        match w {
            "levelnfc" => level.format.0 = Some(v),
            "levelnfcn" => level.format.1 = Some(v),
            "leveljc" => level.align.0 = Some(v),
            "leveljcn" => level.align.1 = Some(v),
            "levelfollow" => level.follow = v,
            "levelstartat" => level.start = Some(v),
            "levellegal" => level.legal = on,
            "levelnorestart" => level.no_restart = on,
            "levelpicture" => level.picture = true,
            "levelnumbers" => self.group.dest = Dest::Skip,
            "li" => level.left = Some(v),
            "fi" => level.first = Some(v),
            _ => {
                let mut run = level.run;
                let read = self.run_word(&mut run, w, n);
                self.lists.level.run = run;
                return read;
            }
        }
        true
    }

    /// Reads control word `w` of a `\pn` group.
    fn pn_word(&mut self, w: &str, n: Option<i32>) -> bool {
        let (on, v) = (n != Some(0), n.unwrap_or(0));
        let lists = &mut self.lists;
        let pn = &mut lists.pn;
        let number = |style| Some(Format::Number(style));
        match w {
            "pnlvl" if pn.section.is_none() => {
                let index = usize::try_from(v).unwrap_or(0).clamp(1, LIST_LEVELS) - 1;
                let defaults = lists.sections.get(index).cloned().flatten().unwrap_or_default();
                *pn = Pn { index, section: None, restarts: None, ..defaults };
            }
            "pnlvlblt" => pn.format = Some(Format::Bullet),
            "pnlvlcont" => pn.skipped = true,
            "pndec" => pn.format = number(NumberStyle::Arabic),
            "pnucltr" => pn.format = number(NumberStyle::UpperLetters),
            "pnucrm" => pn.format = number(NumberStyle::UpperRoman),
            "pnlcltr" => pn.format = number(NumberStyle::LowerLetters),
            "pnlcrm" => pn.format = number(NumberStyle::LowerRoman),
            _ if OTHER_FORMATS.contains(&w) => {
                (pn.format, pn.other) = (Some(Format::Other), OTHER_FORMATS.iter().position(|f| *f == w));
            }
            "pnstart" => pn.start = Some(v),
            "pnindent" => pn.indent = Some(v),
            "pnhang" => pn.hangs = on,
            "pnprev" => pn.previous = on,
            "pnrestart" => pn.restarts = Some(on),
            "pnqr" => pn.right = true,
            "pnql" | "pnqc" => pn.right = false,
            _ => {
                let Some(w) = w.strip_prefix("pn") else { return false };
                let mut run = pn.run;
                let read = self.run_word(&mut run, w, n);
                self.lists.pn.run = run;
                return read;
            }
        }
        true
    }

    /// Sets the character formatting of control word `w` in `run`; false when it isn't one.
    fn run_word(&mut self, run: &mut RunProps, w: &str, n: Option<i32>) -> bool {
        let on = Some(n != Some(0));
        let shift = f64::from(n.unwrap_or(6));
        match w {
            "plain" => *run = RunProps::default(),
            "f" => run.font = self.marker_font(n.unwrap_or(0)),
            "fs" => run.half_points = Some(f64::from(n.unwrap_or(24))),
            "b" => run.bold = on,
            "i" => run.italic = on,
            "ulnone" => run.underline = Some(false),
            // `\ulc` is the underline's color.
            _ if w.starts_with("ul") && w != "ulc" => run.underline = on,
            "strike" | "striked" => run.strike = on,
            "caps" => run.caps = on,
            "scaps" => run.small_caps = on,
            "super" => run.script = Some(docx::Script::Super),
            "sub" => run.script = Some(docx::Script::Sub),
            "nosupersub" => run.script = Some(docx::Script::Normal),
            "up" => run.shift = Some(shift),
            "dn" => run.shift = Some(-shift),
            "cf" => {
                let color = n.unwrap_or(0);
                let rgb = usize::try_from(color).ok().and_then(|i| self.colors.get(i)).copied().flatten();
                if let Some(rgb) = rgb {
                    self.lists.colors.entry(rgb).or_insert(color);
                }
                run.color = Some(rgb);
            }
            "v" => run.hidden = on,
            _ => return false,
        }
        true
    }

    /// The place in [`FileLists::font_names`] of the font table's font `number`.
    fn marker_font(&mut self, number: i32) -> Option<usize> {
        let lists = &mut self.lists;
        if let Some(&place) = lists.font_places.get(&number) {
            return Some(place);
        }
        let place = lists.font_names.len();
        if place >= MAX_TABLE {
            return None;
        }
        lists.font_names.push(self.fonts.get(&number).cloned().unwrap_or_default());
        lists.font_numbers.push(number);
        lists.font_places.insert(number, place);
        Some(place)
    }

    /// Is font `font` of a character's formatting one with symbols at its own codes?
    fn draws_symbols(&self, font: Option<i32>) -> bool {
        let number = font.unwrap_or(self.default_font);
        self.font_sets.get(&number).is_some_and(|s| s.charset == Some(2)) || self.fonts.get(&number).is_some_and(|f| symbol_font(f).is_some())
    }

    /// Byte `b`, of code page `page`, in part `part` of the list destinations. False: it is read as a
    /// byte of the document's text is, and [`Self::list_text`] takes its character.
    pub(super) fn list_byte(&mut self, part: Part, b: u8, page: u16) -> bool {
        if part != Part::Drawn {
            self.lists.unit(part, Unit::Byte(b, page));
        }
        part != Part::Drawn
    }

    /// Character `c` in part `part` of the list destinations.
    pub(super) fn list_text(&mut self, part: Part, c: char) {
        if part != Part::Drawn {
            self.lists.unit(part, Unit::Char(c));
            return;
        }
        if self.left_out() || matches!(c, '\n' | '\r') || self.covered() {
            return;
        }
        let chars = self.group.chars;
        match self.flow.drawn.last_mut() {
            Some((s, f)) if *f == chars => s.push(c),
            _ => self.flow.drawn.push((c.to_string(), chars)),
        }
    }

    /// The group of part `part` has ended, and the group it is in is the current one again.
    pub(super) fn end_list_part(&mut self, part: Part) {
        match part {
            Part::List => {
                let list = std::mem::take(&mut self.lists.list);
                if let Some(definition) = self.lists.lists.define(list.levels) {
                    self.lists.defined.insert(list.id, (definition, list.kinds));
                }
            }
            Part::Level => {
                let draft = std::mem::take(&mut self.lists.level);
                match self.group.dest {
                    Dest::List(Part::List) => {
                        let index = self.lists.list.levels.len();
                        if let Some(kind) = self.lists.list.kinds.get_mut(index) {
                            *kind = draft.kind();
                            let level = self.level(&draft, index);
                            self.lists.list.levels.push(level);
                        }
                    }
                    Dest::List(Part::Change) if self.lists.list_override.read < LIST_LEVELS => {
                        let level = self.level(&draft, self.lists.list_override.read);
                        self.lists.change.level = Some((level, draft.kind()));
                    }
                    _ => {}
                }
            }
            Part::Change => {
                let change = std::mem::take(&mut self.lists.change);
                let given = &mut self.lists.list_override;
                let index = given.read;
                given.read += 1;
                let (Some(start), Some(kind)) = (given.starts.get_mut(index), given.kinds.get_mut(index)) else { return };
                if change.starts {
                    let level_start = || change.level.as_ref().map(|(l, _)| l.start);
                    *start = change.start.map(count_from).or_else(level_start);
                }
                if change.formats
                    && let Some((level, own)) = change.level
                {
                    *kind = Some(own);
                    given.levels.push(level);
                }
            }
            Part::Override => {
                let given = std::mem::take(&mut self.lists.list_override);
                // A paragraph with `\ls0` is in no list.
                let Some(&(definition, mut kinds)) = self.lists.defined.get(&given.list).filter(|_| given.ls != 0) else { return };
                if self.lists.instances.contains_key(&given.ls) {
                    return;
                }
                for (kind, own) in kinds.iter_mut().zip(given.kinds) {
                    *kind = own.unwrap_or(*kind);
                }
                if let Some(num) = self.lists.lists.instance(definition, given.starts, given.levels) {
                    self.lists.instances.insert(given.ls, (num, kinds));
                }
            }
            Part::Pn => {
                let mut pn = std::mem::take(&mut self.lists.pn);
                if let Some(section) = pn.section.take() {
                    // The font of a number's texts is this group's, whatever font the paragraphs
                    // that take them have. The codes of a bullet are read with its font.
                    if pn.format != Some(Format::Bullet) {
                        let read = |units: &[Unit]| Rc::new(self.in_font(units, pn.run.font).chars().map(Unit::Char).collect::<Vec<_>>());
                        (pn.before, pn.after) = (read(&pn.before), read(&pn.after));
                    }
                    pn.text = self.pn_text(&pn);
                    if let Some(defaults) = self.lists.sections.get_mut(section) {
                        *defaults = Some(pn);
                        self.lists.older.level_id = None;
                    }
                    return;
                }
                let covered = self.covered();
                let bytes = size_of::<Pn>() + size_of_val(&**pn.before) + size_of_val(&**pn.after);
                // The paragraph after a covered cell can go on with its numbering.
                let kept = if covered { &mut self.lists.covered } else { &mut self.lists.lists };
                if kept.keep(bytes) {
                    pn.text = self.pn_text(&pn);
                    (pn.before, pn.after) = Default::default();
                    self.group.para.pn = Some(self.lists.pns.len());
                    if !covered {
                        self.flow.last.pn = self.group.para.pn;
                    }
                    self.lists.pns.push(pn);
                }
            }
            Part::Table | Part::Text | Part::Drawn | Part::Before | Part::After => {}
        }
    }

    /// Level `index` of a list as `draft` gives it.
    fn level(&self, draft: &LevelDraft, index: usize) -> Level {
        let format = match draft.format.1.or(draft.format.0).unwrap_or(0) {
            0 => Format::Number(NumberStyle::Arabic),
            1 => Format::Number(NumberStyle::UpperRoman),
            2 => Format::Number(NumberStyle::LowerRoman),
            3 => Format::Number(NumberStyle::UpperLetters),
            4 => Format::Number(NumberStyle::LowerLetters),
            22 => Format::Number(NumberStyle::TwoDigits),
            62 => Format::Number(NumberStyle::ThreeDigits),
            23 => Format::Bullet,
            255 => Format::None,
            _ => Format::Other,
        };
        // The first character is the length of the text, in UTF-16 code units, and the characters 0
        // to 8 of the text stand for the numbers of the levels.
        let (length, units) = draft.text.split_first().map_or((0, &[][..]), |(first, units)| (first.code().unwrap_or(0), units));
        let mut written = if format == Format::Bullet { self.bullet(units, draft.run.font) } else { self.in_font(units, draft.run.font) };
        // Where the length is too long, the `;` that ends the group isn't in the text.
        if units.last().and_then(|u| u.code()) == Some(b';') && written.encode_utf16().count() <= usize::from(length) {
            written.pop();
        }
        let (mut text, mut read) = (String::new(), 0);
        for c in written.chars() {
            read += c.len_utf16();
            if read > usize::from(length) {
                break;
            }
            let piece = match c {
                _ if format == Format::Bullet && c.is_control() => continue,
                _ if format == Format::Bullet => c.into(),
                '\0'..='\u{8}' => format!("%{}", u32::from(c) + 1),
                _ => number_piece(c),
            };
            if text.len() + piece.len() > MAX_MARKER {
                break;
            }
            text.push_str(&piece);
        }
        Level {
            index,
            start: draft.start.map_or(1, count_from),
            format,
            text,
            suffix: match draft.follow {
                1 => " ",
                2 => "",
                _ => "\t",
            },
            right: draft.align.1.or(draft.align.0) == Some(2),
            legal: if draft.legal { Legal::Before } else { Legal::No },
            restart: draft.no_restart.then_some(0),
            para: ParaProps::indents(draft.left.map(f64::from), draft.first.map(f64::from)),
            run: draft.run,
            ..Level::default()
        }
    }

    /// The characters of a marker's text in font `font`, given by its place in
    /// [`FileLists::font_names`]: its bytes are read in that font's code page.
    fn in_font(&self, units: &[Unit], font: Option<usize>) -> String {
        let number = font.and_then(|i| self.lists.font_numbers.get(i));
        decoded(units, number.map(|&n| self.font_page(n, false)))
    }

    /// The characters of a bullet as [`Self::in_font`] gives them, but in a symbol font those at the
    /// codes the file gives.
    fn bullet(&self, units: &[Unit], font: Option<usize>) -> String {
        let number = font.and_then(|i| self.lists.font_numbers.get(i)).copied();
        let Some(number) = number.filter(|&n| self.draws_symbols(Some(n))) else { return self.in_font(units, font) };
        let named = self.fonts.get(&number).is_some_and(|f| symbol_font(f).is_some());
        let symbol = |unit: &Unit| match (unit.code(), *unit) {
            (Some(code @ (0x20..=0x7E | 0xA0..)), _) if named => char::from(code),
            (Some(code @ 0x20..), _) => char::from_u32(0xF000 + u32::from(code)).unwrap_or_default(),
            (_, Unit::Char(c)) => c,
            (_, Unit::Byte(b, _)) => char::from(b),
        };
        units.iter().map(symbol).collect()
    }

    /// The list instance and level that count paragraph `para`. None: the paragraph is in no list.
    /// `table`: it is in a table.
    fn list_of(&mut self, para: &Para, table: bool) -> Option<List> {
        let level = usize::try_from(para.ilvl).unwrap_or(LIST_LEVELS);
        let instance = self.lists.instances.get(&para.ls).copied().filter(|&(num, _)| self.lists.lists.para(num, level).is_some());
        if let (None, Some(id)) = (instance, para.pn) {
            return self.pn_level(id);
        }
        // Simple numbers go on only in paragraphs that follow each other, or that are in the same
        // table. A paragraph at level 12 has no number and doesn't end them.
        if !table && para.ilvl != 12 {
            self.lists.older.simple_used = 0;
        }
        let (num, kinds) = instance?;
        Some(List { num, level, kind: kinds.get(level).copied().unwrap_or_default(), older: false, bullet: false, other: false })
    }

    /// The list instance that counts the paragraphs with the `\pn` at `id` in [`FileLists::pns`],
    /// with that numbering at its level. None: the paragraph has no number.
    fn pn_level(&mut self, id: usize) -> Option<List> {
        let pn = self.lists.pns.get(id).filter(|pn| !pn.skipped)?.clone();
        let (level, bullet, other) = (pn.index, pn.format == Some(Format::Bullet), pn.format == Some(Format::Other));
        let num = if pn.simple { self.simple_list(id, pn)? } else { self.multilevel_list(id, pn)? };
        Some(List { num, level, kind: Kind::Usual, older: true, bullet, other })
    }

    /// A list instance without levels.
    fn new_list(&mut self) -> Option<usize> {
        let definition = self.lists.lists.define(vec![])?;
        self.lists.lists.instance(definition, [None; LIST_LEVELS], vec![])
    }

    /// The list instance that counts the paragraphs with simple numbering `pn`, number `id`.
    fn simple_list(&mut self, id: usize, pn: Pn) -> Option<usize> {
        let used = self.lists.older.simple_used;
        if let Some(s) = self.lists.older.simple.iter().take(used).find(|s| s.id == id) {
            return Some(s.num);
        }
        let same = self.lists.older.simple.iter().take(used).position(|s| s.pn.goes_on(&pn));
        // Past the most, the last one gives its place up.
        let at = same.unwrap_or(used.min(LIST_LEVELS - 1));
        let num = match self.lists.older.simple.get(at) {
            Some(s) => s.num,
            None => self.new_list()?,
        };
        self.lists.lists.set_level(num, pn.level(pn.level_text("")), same.is_none());
        let simple = Simple { pn, id, num };
        match self.lists.older.simple.get_mut(at) {
            Some(s) => *s = simple,
            None => self.lists.older.simple.push(simple),
        }
        self.lists.older.simple_used = used.max(at + 1);
        Some(num)
    }

    /// The list instance that counts the paragraphs with multilevel numbering, with `pn`, number
    /// `id`, as one of its levels.
    fn multilevel_list(&mut self, id: usize, pn: Pn) -> Option<usize> {
        self.lists.older.simple_used = 0;
        let num = match self.lists.older.level_list {
            Some(num) if self.lists.older.level_id == Some(id) => return Some(num),
            Some(num) => num,
            None => self.new_list()?,
        };
        (self.lists.older.level_list, self.lists.older.level_id) = (Some(num), Some(id));
        let index = pn.index;
        for i in 0..=index {
            let defaults = self.lists.sections.get(i).cloned().flatten();
            let (Some(defaults), Some(level)) = (defaults, self.lists.older.levels.get_mut(i)) else { continue };
            let known = level.defaults.as_ref().is_some_and(|d| d.goes_on(&defaults));
            level.defaults = Some(defaults.clone());
            // A level before this one is the section's when no paragraph has set it, or when the
            // sections before had another one.
            if i < index && (level.pn.is_none() || !known) {
                self.set_pn_level(num, Pn { restarts: None, ..defaults });
            }
        }
        for i in 0..=index {
            let own = if i == index { Some(pn.clone()) } else { self.lists.older.levels.get(i).filter(|l| l.stale).and_then(|l| l.pn.clone()) };
            if let Some(own) = own {
                self.set_pn_level(num, own);
            }
            let section = self.lists.section;
            let restarts = self.lists.sections.get(i).and_then(|defaults| defaults.as_ref()?.restarts);
            if let Some(level) = self.lists.older.levels.get_mut(i)
                && std::mem::replace(&mut level.section, section) != section
                && level.pn.as_ref().and_then(|pn| pn.restarts).or(restarts) == Some(true)
            {
                // The levels after it start again too, as they do after a paragraph at it.
                for restarted in i..LIST_LEVELS {
                    self.lists.lists.restart(num, restarted);
                }
            }
        }
        Some(num)
    }

    /// The marker of a paragraph of list `list` whose mark has font `font`; `drawn` is the text in
    /// the file for it. None: it has none, or that text is it.
    fn marker(&mut self, list: List, font: Option<usize>, drawn: &[(String, Chars)]) -> Option<docx::Marker> {
        let untold = list.kind == Kind::Untold;
        let text: String = if list.older || untold { drawn.iter().map(|(s, _)| s.as_str()).collect() } else { String::new() };
        let text = text.trim();
        if list.other && !text.is_empty() {
            // The paragraph after it can have no text of its own, and goes on from this one's number.
            self.lists.lists.count(list.num, list.level);
            return None;
        }
        // The text of a bullet is in the font's own codes, so only a missing one is told from it.
        let is_drawn = |m: &docx::Marker| text.is_empty() || if list.bullet { !m.text.is_empty() } else { m.text.trim() == text };
        let mut marker = self.lists.lists.marker(list.num, list.level, font, &self.lists.font_names)?;
        if !is_drawn(&marker) {
            if untold || list.bullet || !self.lists.lists.count_again(list.num, list.level, text) {
                return None;
            }
            marker = self.lists.lists.marker(list.num, list.level, font, &self.lists.font_names).filter(is_drawn)?;
        }
        Some(marker)
    }

    /// A marker of a level of kind `kind` is shown, whose text `changed` something.
    fn tell(&mut self, kind: Kind, changed: docx::Changed) {
        self.lists.lists.tell(changed);
        self.lists.picture_bullets |= kind == Kind::Picture;
    }

    /// Drops the line being read, which has ended, and tells what its marker changed if it has text.
    /// The number of a note can come after the hidden paragraph mark that follows its place.
    fn finish_line(&mut self) {
        if let Some((kind, changed)) = self.flow.line.untold
            && self.first_char().is_some_and(|(c, _)| c != '\n')
        {
            self.tell(kind, changed);
        }
        self.flow.line = Line::default();
    }

    /// Makes `pn` its level of list instance `num`, which starts again when the level was another.
    fn set_pn_level(&mut self, num: usize, pn: Pn) {
        let index = pn.index;
        let is_set = |l: &PnLevel| !l.stale && l.pn.as_ref().is_some_and(|set| Rc::ptr_eq(&set.text, &pn.text));
        if self.lists.older.levels.get(index).is_none_or(is_set) {
            return;
        }
        let before = index.checked_sub(1).filter(|_| pn.previous).and_then(|i| self.lists.older.levels.get(i));
        let text = pn.level_text(before.map_or("", |l| &l.number));
        // A level of bullets has no number for the levels after it.
        let number = if pn.format == Some(Format::Bullet) || text.len() > MAX_MARKER { String::new() } else { text.clone() };
        let level = pn.level(text);
        let Some(set) = self.lists.older.levels.get_mut(index) else { return };
        let restart = set.pn.as_ref().is_some_and(|old| !old.goes_on(&pn));
        (set.pn, set.number, set.stale) = (Some(pn), number, false);
        if let Some(next) = self.lists.older.levels.get_mut(index + 1) {
            next.stale = true;
        }
        self.lists.lists.set_level(num, level, restart);
    }

    /// The text of the level `pn` gives, as [`Pn::text`] has it.
    fn pn_text(&self, pn: &Pn) -> Rc<str> {
        text_built();
        if pn.format == Some(Format::Bullet) {
            let mut text = self.bullet(&pn.before, pn.run.font);
            text.retain(|c| !c.is_control());
            text.truncate(text.floor_char_boundary(MAX_MARKER));
            return text.into();
        }
        let pieces = |units: &[Unit]| self.in_font(units, pn.run.font).chars().map(number_piece).collect::<String>();
        format!("{}%{}{}", pieces(&pn.before), pn.index + 1, pieces(&pn.after)).into()
    }

    /// Counts `bytes` of a marker; false when the markers are more than [`text::MAX_TEXT`] for each chunk
    /// of the file.
    fn count_marker(&mut self, bytes: usize) -> bool {
        self.lists.marker_bytes = self.lists.marker_bytes.saturating_add(bytes);
        if past(self.lists.marker_bytes, text::MAX_TEXT) {
            (self.lists.too_long, self.full) = (true, true);
        }
        !self.lists.too_long
    }

    /// Remembers where the line's text starts, before a character of it or a note in it is read.
    pub(super) fn begin_line(&mut self) {
        self.flow.line.added = true;
        if !self.flow.line.begun {
            self.flow.line.begun = true;
            self.flow.line.at = self.end();
        }
    }

    /// Where the text read so far ends.
    pub(super) fn end(&self) -> (usize, usize) {
        self.flow.spans.last().map_or((0, 0), |(s, _)| (self.flow.spans.len() - 1, s.len()))
    }

    /// Ends the line being read at control word `w`, places its paragraph's marker where the
    /// paragraph ends too, and gives its paragraph formatting.
    pub(super) fn end_line(&mut self, w: &str) -> Para {
        let (para, mark) = (self.group.para, self.group.chars);
        match w {
            // The marker is on the paragraph's first line with text, in the formatting of the mark
            // that ends the paragraph.
            "line" => {
                if self.flow.line.begun && self.flow.line.first.is_none() {
                    self.flow.line.first = Some(self.flow.paras.len());
                }
                para
            }
            // The cells of a row have their markers.
            "row" | "nestrow" => {
                if self.flow.line.begun {
                    self.end_marked(para, mark, true);
                }
                self.flow.drawn.clear();
                self.finish_line();
                para
            }
            _ => {
                let (para, _) = self.end_marked(para, mark, para.table);
                self.finish_line();
                para
            }
        }
    }

    /// Ends the paragraph being read at a hidden or deleted paragraph mark: the next one goes on in
    /// its line, or starts one after a line break.
    pub(super) fn join_line(&mut self) {
        // A paragraph that is all hidden has no marker.
        if !self.flow.line.added {
            self.flow.drawn.clear();
            return;
        }
        let para = self.group.para;
        let (para, marked) = self.end_marked(para, self.group.chars, para.table);
        // A line of a note alone has no text, but the next paragraph goes on in it.
        let after_break = self.flow.spans.last().is_some_and(|(s, _)| s.ends_with('\n')) && !self.flow.line.is_at(self.end());
        if after_break {
            self.finish_line();
            return;
        }
        (self.flow.line.first, self.flow.line.added) = (None, false);
        self.flow.line.joined = marked.then_some(para);
        self.flow.line.unmarked = !marked;
    }

    /// Places the marker of the cell that ends, and ends its line.
    pub(super) fn end_cell_line(&mut self) {
        self.end_marked(self.group.para, self.group.chars, true);
        self.finish_line();
    }

    /// The formatting of the last paragraph of the document's text, a note, a header or a footer,
    /// which no paragraph mark ends, with its marker placed.
    pub(super) fn end_text(&mut self) -> Para {
        let last = self.flow.last;
        if !self.flow.line.begun && self.flow.drawn.is_empty() {
            return last;
        }
        let mark = self.flow.spans.last().map(|(_, chars)| *chars).unwrap_or_default();
        let (para, _) = self.end_marked(last, mark, last.table);
        self.finish_line();
        para
    }

    /// Places the marker of the paragraph being read on its first line with text, as
    /// [`Self::place_marker`] does. Gives the formatting of its last line, and whether it has a
    /// marker.
    fn end_marked(&mut self, mut para: Para, mark: Chars, table: bool) -> (Para, bool) {
        let first = self.flow.line.first.and_then(|first| Some((first, *self.flow.paras.get(first)?)));
        let Some((first, line)) = first else { return self.place_marker(para, mark, table) };
        let (line, marked) = self.place_marker(Para { ls: para.ls, ilvl: para.ilvl, pn: para.pn, ..line }, mark, table);
        if marked && !table {
            // The text after a line break starts at the start indent.
            for later in self.flow.paras.iter_mut().skip(first + 1).chain([&mut para]) {
                (later.left, later.right, later.first) = (later.left.or(line.left), later.right.or(line.right), Some(0));
                later.rtl = later.rtl.or(line.rtl);
            }
        }
        if let Some(p) = self.flow.paras.get_mut(first) {
            *p = line;
        }
        (para, marked)
    }

    /// Places the marker of the line being read, whose paragraph has formatting `para` and a mark
    /// with formatting `mark`. Gives the paragraph's formatting with its list, and whether the
    /// paragraph has a marker. `table`: it is in a table.
    fn place_marker(&mut self, mut para: Para, mark: Chars, table: bool) -> (Para, bool) {
        let mut drawn = std::mem::take(&mut self.flow.drawn);
        if let Some(line) = self.flow.line.joined {
            // The line keeps its marker and the indents that go with it.
            (para.list, para.marker_tab, para.right_marker) = (line.list, line.marker_tab, line.right_marker);
            (para.left, para.right, para.first, para.rtl) = (line.left, line.right, line.first, line.rtl.or(para.rtl));
            return (para, true);
        }
        let list = self.list_of(&para, table);
        // A marker takes time in the length of its level's text, also when it is blank or hidden.
        let level_bytes = list.map_or(0, |l| self.lists.lists.text_len(l.num, l.level));
        if !self.count_marker(level_bytes) {
            return (para, true);
        }
        // A table row has one paragraph for all its cells, which no cell's list indents.
        if !table && let Some(level) = list.and_then(|l| self.lists.lists.para(l.num, l.level)) {
            let (start, first) = (level.start.map(|v| v as i32), level.first.map(|v| v as i32));
            // The start of a right-to-left paragraph is on the right.
            let own = if para.rtl == Some(true) { &mut para.right } else { &mut para.left };
            // Writers leave out a first-line indent of 0 next to the paragraph's own start indent.
            para.first = para.first.or(if own.is_some() { Some(0) } else { first });
            *own = own.or(start);
        }
        let begun = self.flow.line.begun;
        // The tab still waits in a cell that has no text.
        if (table && list.is_some()) || !drawn.is_empty() {
            self.cell_tab();
        }
        if !begun {
            self.flow.line.at = self.end();
        }
        let rtl = para.rtl == Some(true);
        // In right-aligned type a tab would leave the marker at the left edge, away from its text,
        // and in a right-to-left paragraph its width would follow the length of the text.
        let spaced = table || rtl || para.justify == Justify::Right;
        let font = self.marker_font(mark.font.unwrap_or(self.default_font));
        let marker = list.and_then(|l| Some((l, self.marker(l, font, &drawn)?)));
        // Numbers can make a marker longer than its level's text, also one that a list draws.
        let marker_bytes = marker.as_ref().map_or(level_bytes, |(_, m)| m.text.len().max(level_bytes));
        if !self.count_marker(marker_bytes - level_bytes) {
            return (para, true);
        }
        // The first-line indent of a line without a marker to hang before the start indent, and of a
        // right-to-left one with its marker placed as text: only a list hangs at the right.
        let indented = para.first.map(|v| v.max(0));
        let Some((List { kind, .. }, m)) = marker else {
            let marked = !drawn.is_empty();
            let bytes: usize = drawn.iter().map(|(s, _)| s.len()).sum();
            if !self.count_marker(bytes.saturating_sub(level_bytes)) {
                return (para, marked);
            }
            if marked && !table && (self.flow.line.unmarked || rtl) {
                para.first = indented;
            }
            if self.flow.line.unmarked {
                return (para, marked);
            }
            para.marker_tab = !spaced && drawn.last().is_some_and(|(s, _)| s.ends_with('\t'));
            if spaced {
                for (s, _) in &mut drawn {
                    *s = s.replace('\t', " ");
                }
            }
            self.insert(drawn);
            return (para, marked);
        };
        if m.text.is_empty() {
            // The characters of a picture bullet can be blank, and the picture is missing.
            if m.run.hidden != Some(true) && !self.flow.line.unmarked {
                self.flow.line.untold = Some((kind, m.changed));
            }
            // The tab after a blank marker takes the first line's text to the start indent.
            if !table && m.suffix == "\t" {
                para.first = indented;
            }
            return (para, true);
        }
        // The list draws its marker in the font of the paragraph's first character.
        let text_font = self.first_char().map(|(_, c)| c.font);
        let in_symbols = begun && text_font.is_some_and(|f| self.draws_symbols(f));
        // A paragraph with a marker is left to right unless it says otherwise, whatever script its
        // text starts in, so that its marker is on that side.
        let direction = para.rtl.or(Some(false));
        if !table && m.list.is_some() && !in_symbols {
            // A list draws no marker in a line without text.
            self.flow.line.untold = Some((kind, m.changed));
            (para.rtl, para.list, para.right_marker) = (direction, m.list, m.right);
            return (para, true);
        }
        // A marker in the middle of a line, after a hidden paragraph mark, is left out, and the line
        // has none to hang before the start indent.
        if self.flow.line.unmarked {
            if !table {
                para.first = indented;
            }
            return (para, true);
        }
        if !table {
            if !begun {
                return (para, true);
            }
            para.rtl = direction;
            para.marker_tab = m.suffix == "\t" && !spaced;
            para.right_marker = m.right && para.marker_tab;
            if rtl {
                para.first = indented;
            }
        }
        self.tell(kind, m.changed);
        let mut chars = mark;
        if m.not_in_mark_font {
            chars.font = text_font.flatten().filter(|&f| !self.draws_symbols(Some(f)));
        }
        self.format(&mut chars, &m.run);
        let suffix = match m.suffix {
            _ if !begun => "",
            "\t" if spaced => " ",
            s => s,
        };
        let text = m.text + suffix;
        if !self.count_marker(text.len().saturating_sub(marker_bytes)) {
            return (para, true);
        }
        self.insert(vec![(text, chars)]);
        (para, true)
    }

    /// The first character of the line being read and its formatting: the line break at its end when a
    /// line that a note began has no text.
    fn first_char(&self) -> Option<(char, Chars)> {
        let (span, at) = self.flow.line.at;
        let first = |s: &str, chars: &Chars| s.chars().next().map(|c| (c, *chars));
        let own = self.flow.spans.get(span).and_then(|(s, chars)| first(s.get(at..)?, chars));
        // A note's place can be in an empty run.
        own.or_else(|| self.flow.spans.iter().skip(span + 1).find_map(|(s, chars)| first(s, chars)))
    }

    /// Applies a marker's own formatting `run` over that of its paragraph's mark. The marker isn't
    /// underlined or hidden like the mark.
    fn format(&self, chars: &mut Chars, run: &RunProps) {
        if let Some(&number) = run.font.and_then(|i| self.lists.font_numbers.get(i)) {
            chars.font = Some(number);
        }
        chars.half_points = run.half_points.map_or(chars.half_points, |v| v as i32);
        chars.bold = run.bold.unwrap_or(chars.bold);
        chars.italic = run.italic.unwrap_or(chars.italic);
        chars.caps = run.caps.unwrap_or(chars.caps);
        chars.small_caps = run.small_caps.unwrap_or(chars.small_caps);
        chars.strike = run.strike.unwrap_or(chars.strike);
        chars.script = match run.script {
            Some(docx::Script::Normal) => Script::Normal,
            Some(docx::Script::Super) => Script::Super,
            Some(docx::Script::Sub) => Script::Sub,
            None => chars.script,
        };
        chars.shift = run.shift.map_or(chars.shift, |v| v as i32);
        if let Some(color) = run.color {
            // No entry of the color table is at -1: the default color.
            chars.color = color.and_then(|rgb| self.lists.colors.get(&rgb).copied()).unwrap_or(-1);
        }
        (chars.underline, chars.hidden) = (run.underline.unwrap_or_default(), false);
    }

    /// Puts `runs` before the first character of the line being read. The places of a note's number
    /// and of those written after that point move with their text.
    fn insert(&mut self, runs: Vec<(String, Chars)>) {
        if runs.is_empty() {
            return;
        }
        let (span, at) = self.flow.line.at;
        let mut after = vec![];
        // The place of the first run after the marker, and its bytes that stay before the marker.
        let (mut from, mut cut) = (span, 0);
        if let Some((s, chars)) = self.flow.spans.get_mut(span)
            && at > 0
        {
            match s.get(at..) {
                Some(rest) if !rest.is_empty() || self.reference == Some((span, at)) => {
                    after.push((rest.to_string(), *chars));
                    s.truncate(at);
                    cut = at;
                }
                _ => from += 1,
            }
        }
        let next = (from + after.len()).min(self.flow.spans.len());
        after.extend(self.flow.spans.drain(next..));
        for (text, chars) in runs {
            self.add_run(text, chars);
        }
        // Where each run after the marker went: a run, and the bytes in it before them.
        let moved: Vec<_> = after.into_iter().map(|(text, chars)| self.add_run(text, chars)).collect();
        let place = |(run, byte): (usize, usize)| {
            let own = if run == from { byte.checked_sub(cut)? } else { byte };
            let &(to, before) = moved.get(run.checked_sub(from)?)?;
            Some((to, before + own))
        };
        self.reference = self.reference.map(|r| place(r).unwrap_or(r));
        for (run, bytes) in self.flow.numbers.iter_mut().rev() {
            let Some((to, start)) = place((*run, bytes.start)) else { break };
            (*run, *bytes) = (to, start..start + bytes.len());
        }
        self.full |= past(self.total(|f| f.spans.len()), MAX_RUNS);
    }

    /// Adds `text` in formatting `chars` at the end of the text being read, and gives its place there.
    fn add_run(&mut self, text: String, chars: Chars) -> (usize, usize) {
        if let Some((s, _)) = self.flow.spans.last_mut().filter(|(_, f)| *f == chars) {
            let before = s.len();
            s.push_str(&text);
            return (self.flow.spans.len() - 1, before);
        }
        self.flow.spans.push((text, chars));
        (self.flow.spans.len() - 1, 0)
    }
}

/// The number a level starts at.
fn count_from(start: i32) -> u32 {
    u32::try_from(start).unwrap_or(0)
}

/// Character `c` of the text of a number, as [`Level::text`] has it.
fn number_piece(c: char) -> String {
    match c {
        '%' => "\0".into(),
        c if c.is_control() => String::new(),
        c => c.into(),
    }
}

/// The text of a `\pn` marker or of its level is written: the tests count how often.
fn text_built() {
    #[cfg(test)]
    tests::BUILT.with(|n| n.set(n.get() + 1));
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use vectorcraft_doc::ParaDirection;
    use vectorcraft_doc::text::ParaList;

    use super::super::{Paint, Story, import};
    use super::*;

    thread_local! {
        /// How many times [`text_built`] has been called in this test.
        pub(super) static BUILT: Cell<usize> = const { Cell::new(0) };
    }

    /// A level of a list: the control words of its format, those after it, and its text with its
    /// length.
    fn level(words: &str, rest: &str, text: &str) -> String {
        format!(r"{{\listlevel{words}\leveljcn0\levelfollow0\levelstartat1{{\leveltext\leveltemplateid1{text};}}{{\levelnumbers\'01;}}{rest}}}")
    }

    /// An RTF file with list number `n` holding the `n`th of `lists`, the list overrides
    /// `overrides`, or one with the number of each list, and `body`.
    fn file(lists: &[String], overrides: &str, body: &str) -> String {
        let table: String = lists.iter().zip(1..).map(|(l, id)| format!(r"{{\list\listtemplateid{id}{l}{{\listname ;}}\listid{id}}}")).collect();
        let own = (1..=lists.len()).map(|id| format!(r"{{\listoverride\listid{id}\listoverridecount0\ls{id}}}")).collect();
        let overrides = if overrides.is_empty() { own } else { overrides.to_string() };
        let fonts = r"{\f0 Arial;}{\f1\fcharset2 Symbol;}{\f2\fnil\fcharset2 Wingdings;}{\f3\fcharset2 Some Signs;}";
        let colors = r"{\colortbl;\red255\green0\blue0;}";
        format!(r"{{\rtf1\ansi\deff0{{\fonttbl{fonts}}}{colors}{{\*\listtable{table}}}{{\*\listoverridetable{overrides}}}{body}}}")
    }

    /// A paragraph holding `text` at level `ilvl` of list override `ls`.
    fn para(ls: usize, ilvl: usize, text: &str) -> String {
        format!(r"\pard\plain\ls{ls}\ilvl{ilvl} {text}\par ")
    }

    fn read(rtf: &str) -> (Story, Vec<String>) {
        import(rtf.as_bytes(), "file.place").unwrap()
    }

    /// The marker that a list draws before each paragraph of `story` ("-": none), and its text.
    fn lines(story: &Story) -> Vec<(String, String)> {
        let text = story.plain_text();
        assert_eq!(text.split('\n').count(), story.paras.len());
        let mut counts = vectorcraft_doc::text::ListCounts::default();
        let marker = |list, line: &str, counts: &mut _| ParaList::next_marker(list, line.is_empty(), counts).unwrap_or_else(|| "-".into());
        text.split('\n').zip(&story.paras).map(|(line, p)| (marker(p.list, line, &mut counts), line.to_string())).collect()
    }

    /// The markers and texts of `story`, each marker before its text.
    fn shown(story: &Story) -> Vec<String> {
        lines(story).into_iter().map(|(marker, text)| format!("{marker} {text}")).collect()
    }

    /// Three levels: 1, 2, 3; a, b, c; and i, ii, iii.
    fn nested() -> String {
        [
            level(r"\levelnfc0\levelnfcn0", r"\fi-360\li720\jclisttab\tx720", r"\'02\'00."),
            level(r"\levelnfc4\levelnfcn4", r"\fi-360\li1440", r"\'02\'01."),
            level(r"\levelnfc2", r"\fi-180\li2160", r"\'02\'02."),
        ]
        .concat()
    }

    #[test]
    fn numbers_come_from_the_list_tables_without_listtext() {
        let body = [
            para(1, 0, "one"),
            para(1, 1, "one a"),
            para(1, 1, "one b"),
            para(1, 2, "one b i"),
            para(1, 0, "two"),
            para(1, 1, "two a"),
            r"\pard plain\par ".into(),
            para(1, 0, "three"),
            r"\pard\ls1\li100\fi0 four\par ".into(),
            r"\pard\ls1\li200 five\par ".into(),
        ]
        .concat();
        let (story, warnings) = read(&file(&[nested()], "", &body));
        assert_eq!(
            shown(&story),
            ["1. one", "a. one a", "b. one b", "i. one b i", "2. two", "a. two a", "- plain", "3. three", "4. four", "5. five"],
            "a deeper level starts again after a number before it, and a plain paragraph doesn't end the list"
        );
        assert_eq!(warnings, Vec::<String>::new());
        let indents: Vec<_> = story.paras.iter().map(|p| (p.laid_out_left_indent(), p.first_line_indent)).collect();
        let (first, second, third) = ((36.0, -18.0), (72.0, -18.0), (108.0, -9.0));
        let expected = [first, second, second, third, first, second, (0.0, 0.0), first, (5.0, 0.0), (10.0, 0.0)];
        assert_eq!(indents, expected, "the level's, or the paragraph's own");
    }

    #[test]
    fn listtext_is_placed_only_without_the_tables() {
        let long = "9".repeat(4 * MAX_MARKER);
        let (story, _) = read(&file(&[], "", &format!(r"\pard{{\listtext {long}\tab}}text\par ")));
        assert_eq!(shown(&story), [format!("- {long}\ttext")], "the text in the file is placed whole");
        let numbered = r"\pard\fi-360\li720{\listtext\pard\plain\b 9)\tab}\ls1 text\par ";
        let (story, _) = read(&file(&[nested()], "", numbered));
        assert_eq!(shown(&story), ["1. text"], "the tables give the marker, once");
        // Without the tables, and with a list or a level the tables don't have.
        for (lists, words) in [(vec![], r"\ls1"), (vec![nested()], r"\ls7"), (vec![nested()], r"\ls1\ilvl5"), (vec![nested()], r"\ls1\ilvl-1")] {
            let (story, _) = read(&file(&lists, "", &numbered.replace(r"\ls1", words)));
            assert_eq!(shown(&story), ["- 9)\ttext"], "{words}");
            let bold: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
            assert_eq!(bold, [("9)\t", "Bold"), ("text", "Regular")], "{words}");
            let stops: Vec<_> = story.paras.iter().flat_map(|p| &p.tabs).map(|t| t.position).collect();
            assert_eq!(stops, [36.0], "{words}: the tab goes to the left indent");
        }
    }

    #[test]
    fn bullets_of_symbol_fonts_are_the_list_bullets_like_them() {
        let bullets = [
            level(r"\levelnfcn23", r"\f1", r"\'01\'b7"),
            level(r"\levelnfcn23", r"\f2", r"\'01\u-3929 ?"),
            level(r"\levelnfcn23", r"\f3", r"\'01n"),
            level(r"\levelnfcn23", r"\f0", r"\'01\endash"),
        ];
        let body: String = (0..4).map(|l| para(1, l, "x")).collect();
        let (story, warnings) = read(&file(&[bullets.concat()], "", &body));
        assert_eq!(shown(&story), ["\u{2022} x", "\u{25AA} x", "\u{25AA} x", "\u{2013} x"]);
        assert_eq!(warnings, Vec::<String>::new());
        // An arrow, and a bullet with a picture.
        let others = [level(r"\levelnfcn23", r"\f2", r"\'01\'d8"), level(r"\levelnfcn23\levelpicture0", r"\f1", r"\'01\'b7")].concat();
        let (story, warnings) = read(&file(&[others], "", &[para(1, 0, "x"), para(1, 1, "y")].concat()));
        assert_eq!(shown(&story), ["\u{2022} x", "\u{2022} y"]);
        assert_eq!(
            warnings,
            [
                "the RTF file's list bullets from a symbol font that no list bullet is like were placed as dots",
                "the RTF file's picture bullets were left out, and the characters it has for them were placed",
            ]
        );
    }

    /// In the file's double-byte code page the byte of Symbol's dot starts a character.
    #[test]
    fn markers_read_in_the_code_page_of_their_font() {
        let lists = [
            level(r"\levelnfcn23", r"\f1", r"\'01\'b7"),
            level(r"\levelnfcn23", r"\f3", r"\'01\'a7"),
            level(r"\levelnfcn0", "", r"\'03\'b5\'da\'00\'d5\'c2"),
        ];
        let older = r"\pard{\*\pn\pnlvlblt\pnf1{\pntxtb\'b7}}x\par\pard{\*\pn\pnlvlbody\pndec{\pntxtb\'b5\'da}}x\par";
        let drawn = r"\pard{\listtext\'b5\'da\tab}x\par";
        let body: String = (1..=3).map(|ls| para(ls, 0, "x")).chain([older.into(), drawn.into()]).collect();
        let (story, _) = read(&file(&lists, "", &body).replace(r"\ansi", r"\ansi\ansicpg936"));
        let dot = "\u{2022} x";
        assert_eq!(shown(&story), [dot, "\u{25AA} x", "- \u{7B2C}1\u{7AE0}\tx", dot, "- \u{7B2C}1\tx", "- \u{7B2C}\tx"]);
        // A Russian font in a Western file.
        let body = [para(1, 0, "x"), r"\pard{\pntext\f3 1\'e0)\tab}{\*\pn\pnlvlbody\pndec\pnf3{\pntxta\'e0)}}x\par".into()].concat();
        let rtf = file(&[level(r"\levelnfcn0", r"\f3", r"\'03\'b9 \'00")], "", &body).replace(r"\f3\fcharset2", r"\f3\fcharset204");
        assert_eq!(shown(&read(&rtf).0), ["- \u{2116} 1\tx", "- 1\u{430})\tx"]);
    }

    #[test]
    fn an_older_bullet_without_its_text_is_the_one_written_in_the_file() {
        let body = r"\pard{\pntext\f1\'b7\tab}{\*\pn\pnlvlblt\pnf1\pnindent360\pnhang}x\par\pard{\*\pn\pnlvlblt\pnf1}y\par";
        let (story, _) = read(&file(&[], "", body));
        assert_eq!(shown(&story), ["- \u{B7}\tx", "- y"]);
        let indents: Vec<_> = story.paras.iter().map(|p| (p.left_indent, p.first_line_indent)).collect();
        assert_eq!(indents, [(18.0, -18.0), (0.0, 0.0)]);
    }

    #[test]
    fn lists_that_share_a_definition_count_on_and_overrides_start_and_format_them() {
        let start = r"{\listoverride\listid1\listoverridecount1{\lfolevel\listoverridestartat\levelstartat5}\ls2}";
        let letters = level(r"\levelnfcn3", "", r"\'02\'00.");
        let format = format!(r"{{\listoverride\listid1\listoverridecount1{{\lfolevel\listoverrideformat{letters}}}\ls3}}");
        let overrides = format!(r"{{\listoverride\listid1\listoverridecount0\ls1}}{start}{format}{{\listoverride\listid9\ls4}}");
        let body: String = [1, 1, 2, 2, 1, 3, 4].into_iter().map(|ls| para(ls, 0, "x")).collect();
        let (story, _) = read(&file(&[nested()], &overrides, &body));
        assert_eq!(shown(&story), ["1. x", "2. x", "5. x", "6. x", "7. x", "H. x", "- x"]);
    }

    #[test]
    fn markers_without_a_list_of_their_own_are_text_in_their_levels_formatting() {
        let lists = [
            level(r"\levelnfcn0", r"\b\cf1\fs40\fi-360\li720", r"\'07Step \'00:").replace(r"\levelfollow0", r"\levelfollow1"),
            level(r"\levelnfcn0", r"\fi-360\li720", r"\'04%1\'00.").replace(r"\levelstartat1", r"\levelstartat7"),
            level(r"\levelnfcn5", "", r"\'02\'00."),
            level(r"\levelnfcn255", r"\fi-360\li720", r"\'00"),
        ];
        let body: String = (1..=4).map(|ls| para(ls, 0, "go")).collect();
        let (story, warnings) = read(&file(&lists, "", &body));
        assert_eq!(shown(&story), ["- Step 1: go", "- %17.\tgo", "1. go", "- go"]);
        assert_eq!(warnings, ["the RTF file's list numbers in a format VectorCraft doesn't have were written in Arabic digits"]);
        let red = Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
        let runs: Vec<_> =
            story.runs.iter().take(2).map(|r| (r.text.as_str(), r.style.font_style.as_str(), r.style.size, r.style.fill == red)).collect();
        assert_eq!(runs, [("Step 1: ", "Bold", 20.0, true), ("go\n%17.\tgo\ngo\ngo", "Regular", 12.0, false)]);
        let stops: Vec<Vec<f64>> = story.paras.iter().map(|p| p.tabs.iter().map(|t| t.position).collect()).collect();
        assert_eq!(stops, [vec![], vec![36.0], vec![], vec![]], "a tab after a marker goes to the left indent");
        let first: Vec<_> = story.paras.iter().map(|p| p.first_line_indent).collect();
        assert_eq!(first, [-18.0, -18.0, 0.0, 0.0], "text without a marker starts at the left indent");
    }

    #[test]
    fn older_numbering_goes_on_through_paragraphs_that_follow_each_other() {
        let numbered = r"{\*\pn\pnlvlbody\pndec\pnstart1\pnindent360\pnhang{\pntxta .}}";
        let body = [
            format!(r"\pard{{\pntext 1.\tab}}{numbered}one\par {{\pntext 2.\tab}}two\par "),
            format!(r"\pard{{\pntext 3.\tab}}{numbered}three\par "),
            r"\pard plain\par ".into(),
            format!(r"\pard{{\pntext 1.\tab}}{numbered}one\par "),
            r"\pard{\*\pn\pnlvlcont}skipped\par ".into(),
            format!(r"\pard{{\pntext 2.\tab}}{numbered}two\par "),
            r"\pard{\pntext\f1\'b7\tab}{\*\pn\pnlvlblt\pnf1{\pntxtb\'b7}}dot\par ".into(),
        ]
        .concat();
        let (story, _) = read(&file(&[], "", &body));
        let texts = ["1. one", "2. two", "3. three", "- plain", "1. one", "- skipped", "2. two", "\u{2022} dot"];
        assert_eq!(shown(&story), texts);
        assert_eq!(story.paras.first().map(|p| (p.left_indent, p.first_line_indent)), Some((18.0, -18.0)));
        // The section's levels, the second one with the number of the first.
        let levels = r"\sectd{\*\pnseclvl1\pndec\pnstart1{\pntxta .}}{\*\pnseclvl2\pnlcltr\pnstart1\pnprev{\pntxtb (}{\pntxta )}}";
        let body = [r"\pard{\*\pn\pnlvl1}one\par ", r"\pard{\*\pn\pnlvl2}one a\par ", r"\pard{\*\pn\pnlvl2}one b\par "].concat();
        let (story, _) = read(&file(&[], "", &format!("{levels}{body}")));
        assert_eq!(shown(&story), ["1. one", "- 1.(a)\tone a", "- 1.(b)\tone b"]);
    }

    #[test]
    fn older_multilevel_numbering_goes_on_through_text_and_takes_each_sections_levels() {
        let heading = |text: &str| format!(r"\pard{{\*\pn\pnlvl1}}{text}\par ");
        let first = r"\sectd{\*\pnseclvl1\pndec\pnstart1{\pntxta .}}{\*\pnseclvl2\pnlcltr\pnstart1\pnprev}";
        let body = [first, &heading("Intro"), r"\pard Body\par ", &heading("Methods")].concat();
        let (story, _) = read(&file(&[], "", &body));
        assert_eq!(shown(&story), ["1. Intro", "- Body", "2. Methods"]);
        // The first level of the next section has another format, and no paragraph there is at it.
        let second = r"\sectd{\*\pnseclvl1\pnucrm\pnstart1{\pntxta .}}{\*\pnseclvl2\pnlcltr\pnstart1\pnprev}\pard{\*\pn\pnlvl2}part\par ";
        let (story, _) = read(&file(&[], "", &format!("{body}{second}")));
        assert_eq!(shown(&story), ["1. Intro", "- Body", "2. Methods", "- I.a\tpart"]);
        // The same defaults in each section, which the headings have a format of their own over.
        let section = r"\sectd{\*\pnseclvl1\pnucrm\pnstart1{\pntxta .}}{\*\pnseclvl2\pnlcltr\pnstart1\pnprev}";
        let own = r"\pard{\*\pn\pnlvl1\pndec\pnstart1{\pntxta .}}";
        let body = format!(r"{section}{own}one\par {own}two\sect{section}\pard{{\*\pn\pnlvl2}}part\par {own}three\par ");
        let (story, _) = read(&file(&[], "", &body));
        assert_eq!(shown(&story), ["1. one", "2. two", "- 2.a\tpart", "3. three"]);
    }

    #[test]
    fn older_multilevel_numbering_starts_again_in_a_section_that_says_so() {
        let goes_on = r"\sectd{\*\pnseclvl1\pndec\pnstart1{\pntxta .}}{\*\pnseclvl2\pnlcltr\pnstart1\pnprev}";
        let restarts = r"\sectd{\*\pnseclvl1\pndec\pnstart1\pnrestart{\pntxta .}}{\*\pnseclvl2\pnlcltr\pnstart1\pnprev}";
        let item = |level: usize, text: &str, end: &str| format!(r"\pard{{\*\pn\pnlvl{level}}}{text}{end}");
        let (par, sect) = (r"\par ", r"\sect ");
        let sections = [
            [restarts, &item(1, "one", par), &item(1, "two", par), &item(2, "part", sect)].concat(),
            [restarts, &item(2, "part", par), &item(1, "two", sect)].concat(),
            [goes_on, &item(2, "part", par), &item(1, "three", r"{\v\sect}")].concat(),
            [restarts, r"\pard more\par ", &item(1, "one", par)].concat(),
        ];
        let expected = ["1. one", "2. two", "- 2.a\tpart", "- 1.a\tpart", "2. two", "- 2.a\tpart", "3. threemore", "1. one"];
        assert_eq!(shown(&read(&file(&[], "", &sections.concat())).0), expected);
        // Headings that say so themselves, in sections that don't.
        let own = |text: &str, end: &str| format!(r"\pard{{\*\pn\pnlvl1\pnrestart}}{text}{end}");
        let body = [goes_on, &own("one", par), &own("two", sect), goes_on, &item(2, "part", par), &own("two", par)].concat();
        assert_eq!(shown(&read(&file(&[], "", &body)).0), ["1. one", "2. two", "- 1.a\tpart", "2. two"]);
        // A paragraph whose `\pn` is that of the paragraph before, in the section before.
        let body = [goes_on, &item(1, "one", par), "two", sect, restarts, r"three\par "].concat();
        assert_eq!(shown(&read(&file(&[], "", &body)).0), ["1. one", "2. two", "1. three"]);
    }

    /// The second level of the numbering has no paragraph, and the first gets another format.
    #[test]
    fn an_older_number_with_those_before_it_follows_their_levels() {
        let levels = r"\sectd{\*\pnseclvl1\pndec{\pntxta .}}{\*\pnseclvl2\pnlcltr\pnprev{\pntxta .}}{\*\pnseclvl3\pnlcrm\pnprev}";
        let third = r"\pard{\*\pn\pnlvl3}x\par ";
        let body = [levels, third, r"\pard{\*\pn\pnlvl1\pndec{\pntxtb (}{\pntxta )}}x\par ", third].concat();
        assert_eq!(shown(&read(&file(&[], "", &body)).0), ["- 1.a.i\tx", "- (1)\tx", "- (1)a.i\tx"]);
    }

    #[test]
    fn older_numbers_follow_the_numbers_written_in_the_file() {
        let item = |format: &str, number: &str| format!(r"\pard{{\pntext {number}\tab}}{{\*\pn\pnlvlbody{format}\pnstart1{{\pntxta .}}}}x\par ");
        // Letters inside numbers, twice, numbers left out, a text that is no number, and a format
        // that lists don't have.
        let (dec, letter, roman) = (r"\pndec", r"\pnlcltr", r"\pnucrm");
        let items = [(dec, "1."), (letter, "a."), (letter, "b."), (dec, "2."), (letter, "a."), (dec, "7."), (dec, "8."), (dec, "3-4.")];
        let more = [(dec, "3."), (letter, "bb."), (roman, "XLIV."), (roman, "XLV."), (roman, "IIII."), (r"\pncard", "One.")];
        let body: String = items.iter().chain(&more).map(|(format, number)| item(format, number)).collect();
        let (story, warnings) = read(&file(&[], "", &body));
        let first = ["1. x", "a. x", "b. x", "2. x", "a. x", "7. x", "8. x", "- 3-4.\tx"];
        assert_eq!(shown(&story).get(..8), Some(&first.map(String::from)[..]));
        assert_eq!(shown(&story).get(8..), Some(&["3. x", "bb. x", "XLIV. x", "XLV. x", "- IIII.\tx", "- One.\tx"].map(String::from)[..]));
        assert_eq!(warnings, Vec::<String>::new());
        // A numbering that goes on after a paragraph without one.
        let body = [item(dec, "1."), item(dec, "2."), r"\pard plain\par ".into(), item(dec, "3."), item(dec, "4.")].concat();
        assert_eq!(shown(&read(&file(&[], "", &body)).0), ["1. x", "2. x", "- plain", "3. x", "4. x"]);
    }

    #[test]
    fn older_numbers_go_on_only_from_a_text_that_is_a_number_in_their_format() {
        let texts = [(r"\pnucltr", "AB", "A", "C"), (r"\pnlcltr", "ab", "a", "c"), (r"\pnucrm", "IC", "I", "III"), (r"\pndec", "+7", "1", "3")];
        // Zeros before a number and the case of letters make no other number.
        let numbers = [(r"\pndec", "07", "1", "8"), (r"\pnucltr", "e", "A", "F")];
        for (format, text, first, third) in texts.into_iter().chain(numbers) {
            let item = |drawn: &str| format!(r"\pard{drawn}{{\*\pn\pnlvlbody{format}\pnstart1{{\pntxta .}}}}x\par ");
            let drawn = |number: &str| item(&format!(r"{{\pntext {number}.\tab}}"));
            let (story, _) = read(&file(&[], "", &[drawn(first), drawn(text), item("")].concat()));
            assert_eq!(shown(&story), [format!("{first}. x"), format!("- {text}.\tx"), format!("{third}. x")], "{format}");
        }
    }

    #[test]
    fn an_older_text_sets_the_count_only_where_it_is_a_number_of_its_format() {
        let texts = [(r"\pnlcrm", "iiii.", "iii. x"), (r"\pnlcltr", "ab.", "c. x"), (r"\pndec", "07.", "8. x"), (r"\pnlcrm", "IV.", "v. x")];
        for (format, odd, third) in texts {
            let item = |drawn: &str| format!(r"\pard{drawn}{{\*\pn\pnlvlbody{format}\pnstart1{{\pntxta .}}}}x\par ");
            let (story, _) = read(&file(&[], "", &[item(""), item(&format!(r"{{\pntext {odd}\tab}}")), item("")].concat()));
            let lines = shown(&story);
            assert_eq!(lines.get(1..), Some(&[format!("- {odd}\tx"), third.to_string()][..]), "{format} {odd}");
        }
    }

    #[test]
    fn older_numberings_in_covered_cells_leave_room_for_the_others() {
        let numbered = r"{\*\pn\pnlvlbody\pndec\pnstart1{\pntxta .}}";
        let many = r"{\pn}".repeat((16 << 20) / size_of::<Pn>() + 1);
        let table = format!(r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl a\cell {many}x\cell\row ");
        let (story, warnings) = read(&file(&[], "", &format!(r"{table}\pard{numbered}b\par ")));
        assert_eq!(shown(&story), ["- a", "1. b"]);
        assert_eq!(warnings, Vec::<String>::new());
        // The cell after a covered one goes on with its numbering, whose first number it has.
        let next = format!(r"\trowd\clmgf\cellx100\clmrg\cellx200\cellx300\pard\intbl a\cell{numbered}x\cell b\cell\row");
        assert_eq!(read(&file(&[], "", &next)).0.plain_text(), "a\t1. b");
    }

    #[test]
    fn older_numbering_that_leaves_out_its_defaults_goes_on_from_the_same_numbering_with_them() {
        for (first, second) in [(r"\pndec\pnstart1", r"\pndec"), (r"\pndec\pnstart1", r"\pnstart1"), (r"\pndec\pnprev", r"\pndec")] {
            let item = |words: &str| format!(r"\pard{{\*\pn\pnlvlbody{words}{{\pntxta .}}}}x\par ");
            for words in [[first, second], [second, first]] {
                let (story, _) = read(&file(&[], "", &words.map(item).concat()));
                assert_eq!(shown(&story), ["1. x", "2. x"], "{words:?}");
            }
            // The first level of the multilevel numbering.
            let item = |words: &str| format!(r"\pard{{\*\pn\pnlvl1{words}{{\pntxta .}}}}x\par ");
            let (story, _) = read(&file(&[], "", &[first, second].map(item).concat()));
            assert_eq!(shown(&story), ["1. x", "2. x"], "{first} and {second} at a level");
        }
        // Another start is another numbering.
        let item = |start: usize| format!(r"\pard{{\*\pn\pnlvlbody\pndec\pnstart{start}{{\pntxta .}}}}x\par ");
        assert_eq!(shown(&read(&file(&[], "", &[item(1), item(5)].concat())).0), ["1. x", "5. x"]);
    }

    #[test]
    fn an_older_number_kept_as_its_text_counts_and_gives_no_warning() {
        let changed = "the RTF file's list numbers in a format VectorCraft doesn't have were written in Arabic digits";
        let item = |drawn: &str| format!(r"\pard{drawn}{{\*\pn\pnlvlbody\pnord\pnstart1{{\pntxta .}}}}x\par ");
        let (first, second) = (item(r"{\pntext 1st.\tab}"), item(r"{\pntext 2nd.\tab}"));
        let (story, warnings) = read(&file(&[], "", &format!("{first}{second}")));
        assert_eq!(shown(&story), ["- 1st.\tx", "- 2nd.\tx"]);
        assert_eq!(warnings, Vec::<String>::new());
        let (story, warnings) = read(&file(&[], "", &format!("{first}{second}{}", item(""))));
        assert_eq!(shown(&story), ["- 1st.\tx", "- 2nd.\tx", "3. x"]);
        assert_eq!(warnings, [changed]);
        // Two formats that lists don't have are two numberings.
        let cardinal = item("").replace(r"\pnord", r"\pncard");
        let (story, _) = read(&file(&[], "", &[&*first, &second, &cardinal, &item(""), &cardinal].concat()));
        assert_eq!(shown(&story), ["- 1st.\tx", "- 2nd.\tx", "1. x", "3. x", "2. x"]);
        // A second level's number with the first level's, which only its text has in its own format.
        let levels = r"\sectd{\*\pnseclvl1\pnord{\pntxta .}}{\*\pnseclvl2\pndec\pnprev{\pntxta .}}";
        let level = |n: usize, drawn: &str| format!(r"\pard{{\pntext {drawn}\tab}}{{\*\pn\pnlvl{n}}}x\par ");
        let (story, warnings) = read(&file(&[], "", &[levels, &level(1, "1st."), &level(2, "1st.1.")].concat()));
        assert_eq!(shown(&story), ["- 1st.\tx", "- 1st.1.\tx"]);
        assert_eq!(warnings, Vec::<String>::new());
    }

    /// A marker that isn't shown is counted, and gives no warning about what its text changed.
    #[test]
    fn a_marker_that_is_left_out_gives_no_warning() {
        let changed = "the RTF file's list numbers in a format VectorCraft doesn't have were written in Arabic digits";
        let picture = "the RTF file's picture bullets were left out, and the characters it has for them were placed";
        let lists = [
            level(r"\levelnfcn5", "", r"\'02\'00)"),
            level(r"\levelnfcn5", "", r"\'02\'00."),
            level(r"\levelnfcn23\levelpicture0", r"\f1", r"\'01\'b7"),
            level(r"\levelnfcn23\levelpicture0", "", r"\'01 "),
        ];
        let read = |body: &str| read(&file(&lists, "", body));
        // An empty paragraph shows neither a marker placed as text nor one that a list draws.
        for (ls, next, warning) in [(1, "- 2)\tx", changed), (2, "2. x", changed), (3, "\u{2022} x", picture)] {
            let empty = para(ls, 0, "");
            let (story, warnings) = read(&(empty.clone() + r"\pard text\par"));
            assert_eq!(shown(&story), ["- ", "- text"], "list {ls}");
            assert_eq!(warnings, Vec::<String>::new(), "list {ls}");
            let (story, warnings) = read(&(empty + &para(ls, 0, "x")));
            assert_eq!(shown(&story), ["- ", next], "list {ls}");
            assert_eq!(warnings, [warning], "list {ls}");
        }
        // The picture of a bullet is missing also where its character is blank.
        let (story, warnings) = read(&para(4, 0, "x"));
        assert_eq!(shown(&story), ["- x"]);
        assert_eq!(warnings, [picture]);
        let (_, warnings) = read(r"\pard{\*\pn\pnlvlbody\pnord}\par\pard text\par");
        assert_eq!(warnings, Vec::<String>::new());
        // After a hidden paragraph mark, a marker that would be text in the middle of the line is left
        // out, and a list draws its own before the line, as in a `.docx` document.
        let joined = |ls: usize| format!(r"\pard plain {{\v\par}}\pard\ls{ls} joined\par ");
        let (story, warnings) = read(&joined(1));
        assert_eq!(shown(&story), ["- plain joined"]);
        assert_eq!(warnings, Vec::<String>::new());
        let (story, warnings) = read(&(joined(1) + &para(1, 0, "x")));
        assert_eq!(shown(&story), ["- plain joined", "- 2)\tx"]);
        assert_eq!(warnings, [changed]);
        let (story, warnings) = read(&joined(2));
        assert_eq!(shown(&story), ["1. plain joined"]);
        assert_eq!(warnings, [changed]);
    }

    /// The number of a note whose place is before a hidden paragraph mark comes after the mark.
    #[test]
    fn a_marker_whose_line_gets_its_text_after_a_hidden_paragraph_mark_gives_its_warning() {
        let changed = "the RTF file's list numbers in a format VectorCraft doesn't have were written in Arabic digits";
        let picture = "the RTF file's picture bullets were left out, and the characters it has for them were placed";
        let lists = [level(r"\levelnfcn5", "", r"\'02\'00."), level(r"\levelnfcn23\levelpicture0", "", r"\'01 ")];
        let read = |body: &str| read(&file(&lists, "", body));
        for (ls, item, next, warning) in [(1, "1. 1body", "2. x", changed), (2, "- 1body", "- x", picture)] {
            let place = format!(r"\pard\plain\ls{ls}\chftn");
            for hidden in [r"{\v\par}", r"{\v\par}\chftn{\v\par}"] {
                let (story, warnings) = read(&format!(r"{place}{hidden}{{\footnote n}}body\par "));
                assert_eq!(shown(&story), [item, "- n"], "list {ls}: {hidden}");
                assert_eq!(warnings, [warning], "list {ls}: {hidden}");
            }
            // The line ends at the text's end, or at a line break before a hidden paragraph mark.
            for end in ["", r"\line{\v\par}\pard after\par"] {
                let (_, warnings) = read(&format!(r"{place}{{\v\par}}{{\footnote n}}body{end}"));
                assert_eq!(warnings, [warning], "list {ls}: {end:?}");
            }
            // The item is counted once.
            let (story, _) = read(&(format!(r"{place}{{\v\par}}{{\footnote n}}body\par ") + &para(ls, 0, "x")));
            assert_eq!(shown(&story), [item, next, "- n"], "list {ls}");
            // A line that stays empty shows no marker, also before a line break.
            for (rest, text) in [(r"{\v\par}\par\pard text\par", "- text"), (r"{\v\par}\line body\par", "- body"), (r"\line body\par", "- body")] {
                let (story, warnings) = read(&format!("{place}{rest}"));
                assert_eq!(shown(&story), ["- ", text], "list {ls}: {rest}");
                assert_eq!(warnings, Vec::<String>::new(), "list {ls}: {rest}");
            }
        }
    }

    #[test]
    fn older_letters_and_roman_numbers_past_3999_go_on_from_their_digits() {
        for format in [r"\pnucltr", r"\pnlcltr", r"\pnucrm", r"\pnlcrm"] {
            let item = |drawn: &str| format!(r"\pard{drawn}{{\*\pn\pnlvlbody{format}\pnstart1{{\pntxta .}}}}x\par ");
            let (story, _) = read(&file(&[], "", &[item(r"{\pntext 4000.\tab}"), item("")].concat()));
            assert_eq!(shown(&story), ["4000. x", "4001. x"], "{format}");
        }
    }

    #[test]
    fn an_older_number_0_starts_only_a_list_that_starts_there() {
        for (format, first, third) in [(r"\pndec", "1. x", "3. x"), (r"\pnucltr", "A. x", "C. x"), (r"\pnlcrm", "i. x", "iii. x")] {
            let item = |start: usize, drawn: &str| format!(r"\pard{drawn}{{\*\pn\pnlvlbody{format}\pnstart{start}{{\pntxta .}}}}x\par ");
            let zero = r"{\pntext 0.\tab}";
            let (story, _) = read(&file(&[], "", &[item(1, ""), item(1, zero), item(1, "")].concat()));
            assert_eq!(shown(&story), [first, "- 0.\tx", third], "{format}: a list from 1 goes on");
            let (story, _) = read(&file(&[], "", &[item(0, ""), item(0, ""), item(0, zero), item(0, "")].concat()));
            assert_eq!(shown(&story), ["- 0.\tx", first, "- 0.\tx", first], "{format}: a list from 0 starts again");
        }
    }

    #[test]
    fn list_definitions_past_the_bytes_kept_are_left_out_with_a_warning() {
        let warning = "the RTF file's list definitions past 16 MB were not read, so list numbers and bullets can be missing";
        let bare = r"{\listlevel}".repeat(LIST_LEVELS);
        let mut lists = vec![bare; (16 << 20) / (LIST_LEVELS * size_of::<Level>()) + 1];
        lists.push(level(r"\levelnfcn0", "", r"\'02\'00.").repeat(LIST_LEVELS));
        let named = format!(r"{{\listoverride\listid{}\listoverridecount0\ls1}}", lists.len());
        let (story, warnings) = read(&file(&lists, &named, &para(1, 0, "x")));
        assert_eq!(shown(&story), ["- x"]);
        assert_eq!(warnings, [warning]);
        // The same list in a file without the others.
        let (story, warnings) = read(&file(&lists.split_off(lists.len() - 1), "", &para(1, 0, "x")));
        assert_eq!(shown(&story), ["1. x"]);
        assert_eq!(warnings, Vec::<String>::new());
    }

    /// The code page of the paragraph's font isn't that of the number's text.
    #[test]
    fn older_numbers_go_on_in_paragraphs_with_other_fonts() {
        let item = |font: &str| format!(r"\pard{font}{{\*\pn\pnlvlbody\pndec\pnstart1{{\pntxta .}}}}x\par ");
        let (story, _) = read(&file(&[], "", &[item(r"\f0"), item(r"\f3"), item(r"\f0")].concat()).replace(r"\f3\fcharset2", r"\f3\fcharset238"));
        assert_eq!(shown(&story), ["1. x", "2. x", "3. x"]);
    }

    #[test]
    fn a_level_without_its_text_has_the_marker_written_in_the_file() {
        let bare = r"{\listlevel\levelnfc0\levelstartat1\fi-360\li720}".to_string();
        let empty = level(r"\levelnfcn0", "", r"\'00");
        let body = [r"\pard{\listtext 1.\tab}\ls1 one\par\pard{\listtext 2.\tab}\ls2 two\par", &para(1, 0, "three")].concat();
        let (story, _) = read(&file(&[bare, empty], "", &body));
        assert_eq!(shown(&story), ["- 1.\tone", "- two", "- three"], "an empty text is a marker without one");
        assert_eq!(story.paras.first().map(|p| (p.left_indent, p.first_line_indent)), Some((36.0, -18.0)));
    }

    #[test]
    fn a_list_item_after_a_line_break_and_a_hidden_paragraph_mark_has_its_marker() {
        let list = level(r"\levelnfcn0", "", r"\'02\'00)");
        let body = r"\pard one\line{\v\par}\pard\ls1 two\par\pard\ls1 three\line{\v\par}\pard\ls1 four\par";
        let (story, _) = read(&file(&[list], "", body));
        assert_eq!(shown(&story), ["- one", "- 1)\ttwo", "- 2)\tthree", "- 3)\tfour"]);
    }

    #[test]
    fn a_marker_written_in_the_file_is_next_to_the_text_of_right_aligned_type() {
        let body = r"\pard\qr\fi-360\li720{\listtext 1.\tab}x\par\pard\rtlpar\fi-360\ri720{\listtext 1.\tab}y\par";
        let (story, _) = read(&file(&[], "", body));
        assert_eq!(shown(&story), ["- 1. x", "- 1. y"]);
        assert_eq!(story.paras.iter().map(|p| p.tabs.len()).collect::<Vec<_>>(), [0, 0]);
        assert_eq!(story.paras.last().map(|p| p.first_line_indent), Some(0.0), "text doesn't hang at the right");
    }

    #[test]
    fn a_hidden_list_item_gives_no_marker_and_no_number() {
        let body = r"\pard Intro{\v\par\pard\ls1 hidden\par}\pard  plain\par\pard\ls1 one\par";
        let (story, _) = read(&file(&[nested()], "", body));
        assert_eq!(shown(&story), ["- Intro plain", "1. one"]);
    }

    #[test]
    fn older_numbers_in_a_table_go_down_its_columns() {
        let cell = |number: &str, text: &str| format!(r"{{\pntext {number}.\tab}}{{\*\pn\pnlvlbody\pndec\pnstart1{{\pntxta .}}}}{text}\cell ");
        let row = |cells: [String; 2]| format!(r"\trowd\pard\intbl {}\row ", cells.concat());
        let body = [row([cell("1", "a"), cell("3", "b")]), row([cell("2", "c"), cell("4", "d")])].concat();
        let (story, _) = read(&file(&[], "", &body));
        assert_eq!(shown(&story), ["- 1. a\t3. b", "- 2. c\t4. d"]);
    }

    #[test]
    fn line_end_codes_in_markers_end_no_paragraph() {
        let body = concat!(
            r"\pard{\*\pn\pnlvlblt{\pntxtb x\'0ay}}one\par\pard{\listtext z\'0d\'0a\tab}t\'0dwo\par",
            r"\pard{\listtext w\tab}th\'0aree\par\pard\qc four\par"
        );
        let (story, _) = read(&file(&[], "", body));
        assert_eq!(shown(&story), ["- xy\tone", "- z\ttwo", "- w\tth", "- ree", "- four"], "a line feed in the text ends a paragraph");
        let justify: Vec<_> = story.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justify, [Justify::Left, Justify::Left, Justify::Left, Justify::Left, Justify::Center]);
    }

    #[test]
    fn legal_numbering_writes_only_the_numbers_of_the_levels_before_in_arabic_digits() {
        let levels = [
            level(r"\levelnfcn1", "", r"\'02\'00."),
            level(r"\levelnfcn2\levellegal1", "", r"\'04\'00.\'01."),
            level(r"\levelnfcn4\levellegal1", "", r"\'02\'02."),
        ];
        let body = [para(1, 0, "x"), para(1, 1, "y"), para(1, 2, "z")].concat();
        let (story, warnings) = read(&file(&[levels.concat()], "", &body));
        assert_eq!(shown(&story), ["I. x", "- 1.i.\ty", "a. z"], "a level's own number keeps its format");
        assert_eq!(warnings, Vec::<String>::new());
        let own = levels.concat().replace(r"\levellegal1", r"\levellegal0");
        assert_eq!(shown(&read(&file(&[own], "", &body)).0), ["I. x", "- I.i.\ty", "a. z"]);
    }

    #[test]
    fn lists_in_notes_count_apart_from_those_of_the_text() {
        let body = concat!(
            r"\pard\ls1 one{\footnote\pard\ls1 a\par\pard\ls1 b}\par\pard\ls1 two{\footnote\ftnalt\pard\ls1 d}\par",
            r"\pard\ls1 three{\footnote\pard\ls1 c}\par"
        );
        let (story, _) = read(&file(&[nested()], "", body));
        assert_eq!(shown(&story), ["1. one", "2. two", "3. three", "1. a", "2. b", "3. c", "1. d"]);
        // Simple numbering goes on after a note, also one with a paragraph without it.
        let pn = r"\pard{\*\pn\pnlvlbody\pndec{\pntxta .}}";
        let body = format!(r"{pn}one{{\footnote{pn}a\par\pard b}}\par{pn}two\par");
        assert_eq!(shown(&read(&file(&[], "", &body)).0), ["1. one", "2. two", "1. a", "- b"]);
    }

    #[test]
    fn a_notes_number_stays_in_its_place_when_the_marker_is_put_before_it() {
        let list = [level(r"\levelnfcn0", "", r"\'02\'00)")];
        // The number starts the paragraph; and a hidden paragraph mark is between it and its note.
        for (body, text) in [
            (r"\pard\ls1\chftn{\footnote x}a\par", "- 1)\t1a"),
            (r"\pard\ls1 a\chftn{\v\par}{\footnote x}b\par", "- 1)\ta1b"),
            (r"\pard\ls1 a\b\chftn{\v\par}{\footnote x}b\par", "- 1)\ta1b"),
        ] {
            assert_eq!(shown(&read(&file(&list, "", body)).0), [text, "- x"], "{body}");
        }
    }

    #[test]
    fn list_items_in_headers_have_the_markers_written_in_the_file() {
        let header = r"{\header\pard\ls1{\listtext 7.\tab}h\par}";
        let body = format!(r"{header}\pard\ls1 a\sect{header}\pard\ls1 b\par");
        let (story, _) = read(&file(&[nested()], "", &body));
        assert_eq!(shown(&story), ["1. a", "2. b", "- 7.\th"], "the same header is placed once");
    }

    #[test]
    fn a_deleted_list_item_gives_no_marker_and_no_number() {
        let body = r"\pard\ls1 one\par{\deleted\pard\ls1{\listtext 2.\tab}gone\par}\pard\ls1 two\par";
        assert_eq!(shown(&read(&file(&[nested()], "", body)).0), ["1. one", "2. two"]);
    }

    /// A digit is no trail byte, though the code page's four-byte characters have one there.
    #[test]
    fn a_digit_after_a_lead_byte_stays_in_a_marker() {
        let list = level(r"\levelnfcn0", "", r"\'03\'b51\'00");
        let (story, _) = read(&file(&[list], "", &para(1, 0, "x")).replace(r"\ansi", r"\ansi\ansicpg936"));
        assert_eq!(shown(&story), ["- \u{FFFD}11\tx"]);
    }

    /// The letters of the second level's number make its marker longer than the level's text.
    #[test]
    fn markers_that_lists_draw_count_with_their_numbers() {
        let letters = level(r"\levelnfcn4", "", r"\'02\'01.").replace(r"\levelstartat1", r"\levelstartat3888");
        let list = [level(r"\levelnfcn0", "", r"\'02\'00.") + &letters];
        let rtf = |pairs: usize| file(&list, "", &r"\pard\ls1 a\par\ilvl1 b\par".repeat(pairs));
        let long = format!("{}.", "n".repeat(150));
        let (story, _) = read(&rtf(2));
        assert_eq!(shown(&story), ["1. a".into(), format!("{long} b"), "2. a".into(), format!("{long} b")]);
        assert!(story.paras.iter().all(|p| p.list.is_some()), "the lists draw them");
        // A marker counts as its level's text (`%1.`) when that is longer.
        let mut bytes = 0;
        let fits = |n: &usize| {
            bytes += long.len() + format!("{n}.").len().max(3);
            bytes <= text::MAX_TEXT
        };
        let most = (1..).take_while(fits).count();
        assert_eq!(read(&rtf(most)).0.paras.len(), 2 * most);
        let error = import(rtf(most + 1).as_bytes(), "file.place").err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("the RTF file's list numbers and bullets are too much text to place as type (at most 4 MB)"), "{error}");
    }

    #[test]
    fn a_marker_placed_as_text_starts_its_line_and_is_formatted_like_the_paragraphs_mark() {
        let list = level(r"\levelnfcn0", r"\fi-360\li720", r"\'02\'00)");
        let body = r"\pard plain{\v\par}\pard\ls1  on\par\pard\ls1{\b\fs40 Title\line}body\par";
        let (story, _) = read(&file(&[list], "", body));
        assert_eq!(shown(&story), ["- plain on", "- 2)\tTitle", "- body"], "a marker in the middle of a line is counted and left out");
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("plain on\n2)\t", "Regular", 12.0), ("Title\n", "Bold", 20.0), ("body", "Regular", 12.0)]);
        let indents: Vec<_> = story.paras.iter().map(|p| (p.left_indent, p.first_line_indent)).collect();
        assert_eq!(indents, [(36.0, 0.0), (36.0, -18.0), (36.0, 0.0)]);
    }

    #[test]
    fn markers_in_table_cells_are_text() {
        let body = r"\trowd\pard\intbl a\cell\ls1 b\cell\row\trowd\pard\intbl\ls1 c\cell\cell\row\pard\ls1 after\par";
        let (story, _) = read(&file(&[nested()], "", body));
        assert_eq!(shown(&story), ["- a\t1. b", "- 2. c\t3.", "4. after"], "an empty cell shows its marker");
        let indents: Vec<_> = story.paras.iter().map(|p| p.left_indent).collect();
        assert_eq!(indents, [0.0, 0.0, 36.0], "a list in a cell doesn't indent its row");
        let (story, _) = read(&file(&[], "", r"\trowd\pard\intbl a\cell{\listtext 1)\tab}b\cell\row"));
        assert_eq!(shown(&story), ["- a\t1) b"], "a tab would be the next cell");
    }

    #[test]
    fn line_breaks_and_hidden_paragraph_marks_keep_one_marker() {
        let body = [
            para(1, 0, r"one\line more"),
            para(1, 0, r"\line two"),
            r"\pard\ls1 three{\v\par}\pard\ls1  on\par ".into(),
            r"\pard\ls1\par ".into(),
            r"\pard\rtlpar\ls1 five".into(),
        ]
        .concat();
        let (story, _) = read(&file(&[nested()], "", &body));
        assert_eq!(shown(&story), ["1. one", "- more", "- ", "2. two", "3. three on", "- ", "5. five"], "an empty paragraph is counted");
        let indents: Vec<_> = story.paras.iter().map(|p| (p.left_indent, p.right_indent, p.first_line_indent)).collect();
        assert_eq!(indents.get(..2), Some(&[(36.0, 0.0, -18.0), (36.0, 0.0, 0.0)][..]), "the text after a line break starts at the left indent");
        assert_eq!(indents.last(), Some(&(36.0, 0.0, -18.0)), "a right-to-left list measures its indent from the right");
        assert_eq!(story.paras.last().and_then(|p| p.direction), Some(ParaDirection::RightToLeft));
    }

    #[test]
    fn numbers_out_of_range_end_cleanly() {
        let big = level(r"\levelnfcn0", r"\li2147483647\fi-2147483648", r"\'02\'00.").replace(r"\levelstartat1", r"\levelstartat99999999999");
        let below = level(r"\levelnfcn-9", r"\f-1\cf-1\fs-1", r"\'ff\'00.").replace(r"\levelstartat1", r"\levelstartat-3");
        let many = level(r"\levelnfcn0", "", r"\'02\'00.").repeat(20);
        let body = [
            para(1, 0, "a"),
            para(1, 0, "b"),
            para(2, 0, "c"),
            para(3, 8, "d"),
            para(3, 9, "e"),
            r"\pard\ls-2147483648\ilvl2147483647 f\par ".into(),
            r"\pard{\*\pn\pnlvl99\pndec\pnstart-5\pnindent-2147483648\pnhang}g\par ".into(),
        ]
        .concat();
        let (story, _) = read(&file(&[big, below, many], "", &body));
        let texts = ["- 2147483647.\ta", "- 2147483648.\tb", "- 0.\tc", "1. d", "- e", "- f", "- 0\tg"];
        assert_eq!(shown(&story), texts, "only the first nine levels of a list are read");
        assert_eq!(story.paras.first().map(|p| (p.left_indent, p.first_line_indent)), Some((1296.0, -1296.0)));
    }

    #[test]
    fn too_much_text_of_markers_is_refused() {
        let long = level(r"\levelnfcn0", "", &format!(r"\'ff{}", "x".repeat(255)));
        let cells = |n: usize| file(std::slice::from_ref(&long), "", &format!(r"\pard\intbl\ls1{}\row", r"\cell".repeat(n)));
        assert_eq!(read(&cells(3)).0.plain_text().len(), 255 * 3 + 2);
        let refused = |rtf: String| {
            let error = import(rtf.as_bytes(), "file.place").err().map(|e| e.to_string()).unwrap_or_default();
            assert!(error.contains("the RTF file's list numbers and bullets are too much text to place as type (at most 4 MB)"), "{error}");
        };
        let too_many = text::MAX_TEXT / 255 + 1;
        refused(cells(too_many));
        // Hidden and blank markers, which place nothing, count too.
        let hidden = level(r"\levelnfcn0", r"\v", &format!(r"\'ff{}", "x".repeat(255)));
        let hidden = |n: usize, after: &str| file(std::slice::from_ref(&hidden), "", &format!(r"\pard\intbl\ls1{}\row{after}", r"\cell".repeat(n)));
        assert_eq!(read(&hidden(too_many - 1, "")).0.plain_text().trim(), "");
        refused(hidden(too_many, ""));
        // So does the text that the file has for a marker, without a list and with one whose number
        // it stands for.
        let left = text::MAX_TEXT - 255 * (too_many - 1);
        for pn in ["", r"{\*\pn\pnlvlbody\pncard}"] {
            let drawn = |n: usize| hidden(too_many - 1, &format!(r"\pard\plain{{\pntext {}}}{pn}text\par", "y".repeat(n)));
            assert_eq!(read(&drawn(left)).0.plain_text().trim(), format!("{}text", "y".repeat(left)), "{pn}");
            refused(drawn(left + 1));
        }
        let blank = format!(r"{{\*\pn\pnlvlblt\pnf1{{\pntxtb{}}}}}", r"\'20".repeat(255));
        let blank = |n: usize| file(&[], "", &format!(r"\pard\intbl{blank}{}\row", r"\cell".repeat(n)));
        assert_eq!(read(&blank(too_many - 1)).0.plain_text().trim(), "");
        refused(blank(too_many));
    }

    /// The work of a cell or paragraph isn't in the length of a `\pn` marker that hasn't changed.
    #[test]
    fn the_text_of_an_older_marker_is_written_once() {
        let built = |body: &str| {
            BUILT.set(0);
            read(&file(&[], "", &format!(r"\trowd\pard\intbl{body}\row")));
            BUILT.get()
        };
        // The text of the `\pn`, and that of its level.
        let blank = format!(r"{{\*\pn\pnlvlblt\pnf1{{\pntxtb{}}}}}", r"\'20".repeat(200));
        assert_eq!(built(&format!("{blank}{}", r"\cell".repeat(500))), 2, "simple numbering");
        // A second level in between, whose own `\pn` is written each time, leaves the first as it is.
        let long = format!(r"{{\*\pn\pnlvl1\pndec{{\pntxta {}}}}}", "x".repeat(200));
        assert_eq!(built(&format!("{long}{}", r"{{\*\pn\pnlvl2}\cell}\cell".repeat(50))), 2 + 2 * 50, "multilevel numbering");
        // The section's levels before the paragraph's are written once too.
        let section = format!(r"{{\*\pnseclvl1\pndec{{\pntxta {}}}}}", "x".repeat(200));
        assert_eq!(built(&format!("{section}{}", r"{{\*\pn\pnlvl2}\cell}".repeat(50))), 2 + 2 * 50, "a section's levels");
    }
}
