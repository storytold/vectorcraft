//! Placing an RTF file: its text set as area type with the character and paragraph formatting
//! VectorCraft has, read as the Rich Text Format (RTF) Specification 1.9.1 describes the format
//! (<https://officeprotocoldoc.z19.web.core.windows.net/files/Archive_References/%5BMSFT-RTF%5D.pdf>).
//!
//! - Text: `\par`, `\line` and `\sect` start a new paragraph, and so do `\row` and `\nestrow` (the ends
//!   of table rows, whose cells, ended by `\cell` or `\nestcell`, are separated by tabs). `\tab` is a
//!   tab, `\uN` a Unicode character (the `\ucN` fallback characters after it are skipped), and
//!   `\'hh` a byte in the code page of the font it is set in. Of a `\upr` group's ANSI and
//!   Unicode (`\*\ud`) groups, the Unicode one is read. The control symbols `\~`, `\-` and `\_`
//!   and the control words for quotes, dashes, bullets and special spaces are their characters.
//! - Code pages: a font's is the one its font table entry names with `\cpg`, else the one its
//!   `\fcharset` stands for. A font that names none uses the document's: `\ansicpg`, else the
//!   page of `\ansi`, `\mac`, `\pc` or `\pca`, else Windows-1252. `\fcharset0` is Windows-1252,
//!   except in a Mac Roman document, where it is Mac Roman, and `\fcharset2` (a symbol font) is
//!   Windows-1252 for the text set in it. A code page VectorCraft has no table for counts as not
//!   named. In the East Asian code pages (932, 936, 949, 950) a lead byte and its trail byte are
//!   one character, across two `\'hh` too; a lead byte without its trail byte is U+FFFD in the
//!   formatting the lead byte has.
//! - Character formatting, reset by `\plain`: the font table's font (`\f`, else `\deff`), the size
//!   (`\fs`), bold, italic, underline (every underline style), strikethrough, all caps, small caps,
//!   superscript and subscript, baseline shift (`\up`, `\dn`) and the color table's color (`\cf`).
//! - Paragraph formatting, reset by `\pard`: alignment (`\ql`, `\qc`, `\qr`, `\qj`, `\qd`), left,
//!   right and first-line indents, space before and after, and direction (`\rtlpar`, `\ltrpar`).
//!   `\ql` and `\qr` are the left and right edges in either direction, and a justified (`\qj`)
//!   paragraph marked right to left (`\rtlpar`) ends its last line on the right.
//! - Lists: the number or bullet of a paragraph in a list (`\ls`, `\pn`, `\listtext` or `\pntext`),
//!   and its level's indents where the paragraph gives none ([`lists`]).
//! - Merged cells: the text of cells merged across or down a table is that of the first one ([`merged`]).
//!   The rows' definitions say which cells those are, and a nested row's are in `\*\nesttableprops`.
//! - Notes: a `\footnote` group (`\*\footnote` too) holds a footnote, or an endnote with
//!   `\ftnalt`, and starts in the default formatting. The footnotes and then the endnotes are
//!   placed after the document's text, each from a new paragraph, in their order in the file and
//!   without the blank paragraphs at their ends. An automatic number (`\chftn`) is placed as text
//!   where the file has it: before the note's group, where the last one of that paragraph is, in
//!   the note, or in both. It is 1, 2, 3 for footnotes and i, ii, iii for endnotes, counted
//!   through the document. A note without one keeps the mark its text has and is not counted. A
//!   note in hidden or deleted text, in another note, or in a group nested deeper than
//!   [`MAX_GROUPS`] is left out with a warning. The order and the numbers are VectorCraft's own; a
//!   file that gives its notes a starting number, restarts or another number format gets a warning
//!   that its own numbering is left out.
//! - Headers and footers: the text of each header and footer that a page of the document can show
//!   ([`headers`]) is placed once after the notes, each from a new paragraph and starting in the
//!   default formatting: section after section, first the headers and then the footers, of the first
//!   page, of odd pages (every page, when even pages have none of their own) and of even pages. One
//!   with the same text and formatting as an earlier one, and automatic numbers in the same places,
//!   is not placed again. Their footnotes follow the footnotes of the document's text, and their
//!   endnotes its endnotes. The order and which ones are placed are VectorCraft's own. Those that no
//!   page shows, and those in notes or in other headers and footers, are left out with a warning.
//! - Tracked changes: deleted text (`\deleted`) is left out with its notes, and so is a deleted table
//!   cell (`\cldel`, [`merged`]); inserted text (`\revised`) is kept. There is a warning. A deleted cell in a
//!   row with more or fewer cells than definitions is placed, with a warning of its own. The number or
//!   bullet of a list item is left out with an item whose text and paragraph mark are hidden or deleted,
//!   and so is that of a paragraph that goes on from one whose mark is. The headers and footers of a
//!   section whose text is hidden or deleted are placed like those of any other.
//!
//! Other control words are skipped, and so are hidden text (`\v`) and the groups of destinations
//! that are not the document's text: every other `\*` destination, the style sheet, document
//! information, pictures, objects, shapes, note separators, the text for readers without nested
//! tables (`\nonesttables`) and field instructions (a field's result is read), with the notes,
//! headers and footers in them. A page number, section number, date or time that is a control word
//! (`\chpgn`) has no result in the file and is left out with a warning, and so is a field whose
//! result is empty.
//! Groups nested deeper than [`MAX_GROUPS`] share the formatting of the deepest one read, hidden and
//! deleted text included, but a destination that starts in one of them ends with it. A file whose
//! text, notes, headers and footers together have more than [`MAX_PARAGRAPHS`] paragraphs, more than
//! [`MAX_RUNS`] runs of one formatting or more than [`text::MAX_TEXT`] bytes of note numbers for each
//! chunk of the file ([`limits`]) is refused.

use std::collections::HashMap;
use std::io::{BufReader, Read as _};
use std::ops::Range;
use std::rc::Rc;

use craft_codepage::{MAC_ROMAN_CODE_PAGE, SYMBOL_CODE_PAGE, charset_code_page, is_text_code_page};
use craft_rtf::TextDecoder;
use vectorcraft_doc::source::{Source, SourceError};
use vectorcraft_doc::text::ParaList;
use vectorcraft_doc::{CharPosition, CharStyle, Justify, ParaDirection, ParaStyle, ScriptMetrics, TextRun};

use super::docx::{marker_stop, settle};
use super::files::whole;
use super::limits::{self, past};
use super::stories::{NOTE_NAMES, note_number, story_end};
use super::text::{self, Story};
use super::{Format, Paint, RTF_EXTS, Result, bad};

mod headers;
mod lists;
mod merged;

use headers::Headers;

/// RTF files supported by `file.place` and `document.open`.
pub const FORMAT: Format = Format {
    id: "rtf",
    label: "RTF",
    extensions: RTF_EXTS,
    mime: "application/rtf",
    read: true,
    write: false,
    raster: false,
    options: &[],
    reader: (),
};

/// The deepest group nesting read; deeper groups share the formatting of the deepest one read.
const MAX_GROUPS: usize = 512;
/// The most fonts and colors the font and color tables hold.
const MAX_TABLE: usize = 4096;
/// The reader adds no more characters to a font name once it holds this many bytes.
const MAX_NAME: usize = 256;
/// The most paragraphs placed type takes from one chunk of an RTF file.
const MAX_PARAGRAPHS: usize = 100_000;
/// The most runs of one character formatting placed type takes from one chunk of an RTF file.
const MAX_RUNS: usize = 100_000;

/// What an RTF file starts with, after any white space.
const START: &[u8] = b"{\\rtf";

/// Can a file that starts with `head` be an RTF file: does `{\rtf` follow any white space, or as much
/// of it as fits in `head`?
pub fn may_be_rtf(head: &[u8]) -> bool {
    let start = head.trim_ascii_start();
    start.starts_with(START) || START.starts_with(start)
}

/// Does `{\rtf` follow any leading white space?
pub fn is_rtf(file: Source<'_>) -> std::result::Result<bool, SourceError> {
    let head = file.head();
    let start = head.trim_ascii_start();
    if start.len() >= START.len() || !START.starts_with(start) || head.len() as u64 == file.len() {
        return Ok(start.starts_with(START));
    }
    let reader = BufReader::new(file.reader((head.len() - start.len()) as u64));
    let mut bytes = reader.bytes().skip_while(|byte| matches!(byte, Ok(b) if b.is_ascii_whitespace()));
    for &expected in START {
        if bytes.next().transpose()? != Some(expected) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// All the bytes of the RTF file `file`. A file of more than [`text::MAX_TEXT`] bytes that doesn't fit in
/// the free memory is an error, and so is any file of more than that in the web app. Neither one is
/// read.
pub fn bytes<'a>(file: Source<'a>, cmd: &str) -> Result<&'a [u8]> {
    whole(file, "RTF", cmd)
}

/// Does the RTF file `bytes` close every group it opens? A control symbol's escaped brace (`\{`,
/// `\}`), an escaped backslash (`\\`) and the bytes of `\binN` binary data open and close nothing.
/// A file that ends inside a group was cut short; bytes after the outermost group's closing brace
/// are not checked.
pub fn is_complete(bytes: &[u8]) -> bool {
    group_end(bytes, 0, 0).is_some()
}

/// The closing brace of the outermost of the `depth` groups open at `bytes[at]` (0: of the first
/// group opened from there on); None when the file ends before it.
fn group_end(bytes: &[u8], at: usize, mut depth: usize) -> Option<usize> {
    let mut i = at;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'\\' => {
                let (word, n, end) = control_word(bytes, i + 1);
                if word != "bin" {
                    i += 2;
                    continue;
                }
                // The binary data's length as `import` reads it; data that runs past the end of the
                // file leaves the file incomplete.
                let len = usize::try_from(n.unwrap_or(0)).unwrap_or(0);
                match end.checked_add(len) {
                    Some(next) if next <= bytes.len() => i = next,
                    _ => return None,
                }
                continue;
            }
            b'{' => depth += 1,
            // The document ends where its outermost group closes; bytes after it are not read.
            b'}' if depth <= 1 => return Some(i),
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// The text of an RTF file's `bytes`, then its footnotes and endnotes, then its headers and
/// footers, with their character and paragraph formatting and their lists, and a warning for each
/// kind of content that is left out or placed in another way than the document shows it.
pub fn import(bytes: &[u8], cmd: &str) -> Result<(Story, Vec<String>)> {
    let bytes = whole(Source::Borrowed(bytes), "RTF", cmd)?;
    limits::reading(bytes.len() as u64, || {
        if bytes.len() > text::MAX_TEXT {
            limits::room((bytes.len() as u64).saturating_mul(text::COPIES))?;
        }
        let bytes = bytes.trim_ascii_start();
        if !bytes.starts_with(START) {
            return Err(bad(cmd, "not an RTF file: it doesn't start with {\\rtf"));
        }
        let mut r = Reader { cells: merged::covered_cells(bytes, Reader::default), ..Reader::default() };
        r.read(bytes);
        r.finish(bytes, cmd)
    })
}

/// The control word whose letters start at `bytes[at]`: its name (at most 32 letters), its numeric
/// parameter, and where the text after it starts (a space after it belongs to the word).
fn control_word(bytes: &[u8], at: usize) -> (&str, Option<i32>, usize) {
    let rest = bytes.get(at..).unwrap_or_default();
    let letters = rest.iter().take(32).take_while(|b| b.is_ascii_alphabetic()).count();
    let word = rest.get(..letters).and_then(|w| std::str::from_utf8(w).ok()).unwrap_or_default();
    let mut end = at + letters;
    let negative = bytes.get(end) == Some(&b'-') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit);
    if negative {
        end += 1;
    }
    let digits = bytes.get(end..).unwrap_or_default().iter().take(10).take_while(|b| b.is_ascii_digit()).count();
    let n = bytes
        .get(end..end + digits)
        .filter(|d| !d.is_empty())
        .and_then(|d| std::str::from_utf8(d).ok())
        .and_then(|d| d.parse::<i64>().ok())
        .map(|v| (if negative { -v } else { v }).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
    end += digits;
    if bytes.get(end) == Some(&b' ') {
        end += 1;
    }
    (word, n, end)
}

/// The kind of notes (of [`NOTE_NAMES`]) that the document or section control word `w` with
/// parameter `v` numbers in another way than [`note_number`]: from another number, again on each
/// page or in each section, or in another format.
fn numbered_kind(w: &str, v: i32) -> Option<usize> {
    let w = w.strip_prefix('s').unwrap_or(w);
    let (kind, w, format) = match w.strip_prefix("aftn") {
        Some(w) => (1, w, "nrlc"),
        None => (0, w.strip_prefix("ftn")?, "nar"),
    };
    let other = match w {
        "start" => v != 1,
        "restart" | "rstpg" => true,
        _ => w.starts_with('n') && w != format,
    };
    other.then_some(kind)
}

/// The code page a control word names with parameter `n`, when VectorCraft reads it.
fn readable_page(n: i32) -> Option<u16> {
    u16::try_from(n).ok().filter(|&page| is_text_code_page(page))
}

/// What the characters of the current group are part of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dest {
    /// The document's text.
    Body,
    /// The font table: font names.
    Fonts,
    /// The color table: `\red`, `\green` and `\blue` entries ended by `;`.
    Colors,
    /// The list tables, and the numbers and bullets of paragraphs.
    List(lists::Part),
    /// The definitions and the end of a nested table's row (`\nesttableprops`).
    NestedRow,
    /// Anything else: skipped.
    Skip,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Script {
    #[default]
    Normal,
    Super,
    Sub,
}

/// Character formatting (what `\plain` resets, with the marks of tracked changes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Chars {
    /// The font table's font number; None: the default font (`\deff`).
    font: Option<i32>,
    /// Size in half points.
    half_points: i32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    caps: bool,
    small_caps: bool,
    script: Script,
    /// Baseline shift in half points (up positive).
    shift: i32,
    /// The color table's color number; a number without an entry, or whose entry has no values, gives the default color.
    color: i32,
    /// Hidden text (`\v`): not placed.
    hidden: bool,
}

impl Default for Chars {
    fn default() -> Self {
        Self {
            font: None,
            half_points: 24,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            caps: false,
            small_caps: false,
            script: Script::Normal,
            shift: 0,
            color: 0,
            hidden: false,
        }
    }
}

/// Paragraph formatting (what `\pard` resets); lengths in twips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Para {
    justify: Justify,
    /// None: the paragraph's list level gives this indent, or it is 0; so are the next two.
    left: Option<i32>,
    right: Option<i32>,
    first: Option<i32>,
    before: i32,
    after: i32,
    rtl: Option<bool>,
    /// The list override (`\ls`) and the level in its list (`\ilvl`); no list is number 0.
    ls: i32,
    ilvl: i32,
    /// The number of the paragraph's `\pn` among those read.
    pn: Option<usize>,
    /// In a table (`\intbl`, `\itap`).
    table: bool,
    /// How deep it is in nested tables (`\itap`): 2 is a table in a table's cell.
    itap: i32,
    /// The list that draws the paragraph's marker; a numbered one starts at the paragraph's number.
    list: Option<ParaList>,
    /// The paragraph starts with a marker placed as text and a tab, which goes to its left indent.
    marker_tab: bool,
    /// The paragraph's marker ends where the first line starts and a tab goes after it, so
    /// [`text::area_text`] starts the line further out by the marker's width.
    right_marker: bool,
}

impl std::hash::Hash for Para {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let Self { justify, left, right, first, before, after, rtl, ls, ilvl, pn, table, itap, list, marker_tab, right_marker } = self;
        (std::mem::discriminant(justify), left, right, first, before, after, rtl).hash(state);
        (ls, ilvl, pn, table, itap, list, marker_tab, right_marker).hash(state);
    }
}

/// The state a group keeps: it is restored when the group ends.
#[derive(Clone, Copy, Debug)]
struct Group {
    dest: Dest,
    chars: Chars,
    para: Para,
    /// Text a tracked change deleted (`\deleted`), which is not placed, or inserted (`\revised`).
    deleted: bool,
    inserted: bool,
    /// How many fallback characters follow each `\uN`.
    uc: usize,
    /// A `\upr` group: of its two groups, the ANSI one is skipped and the `\*\ud` one is read.
    upr: bool,
    /// The skipped ANSI text of a `\upr` group.
    ansi: bool,
    /// A `\field` group of the text: the [`Reader::items`] before it.
    field: Option<usize>,
    /// How many table cells and rows had ended ([`merged::Cells::ended`]) at the last `\pard`.
    pard: Option<usize>,
    /// The same at the last `\plain`.
    plain: Option<usize>,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            dest: Dest::Body,
            chars: Chars::default(),
            para: Para::default(),
            deleted: false,
            inserted: false,
            uc: 1,
            upr: false,
            ansi: false,
            field: None,
            pard: None,
            plain: None,
        }
    }
}

/// The document's text, a note, a header or a footer as it is read, or all notes of one kind or all
/// headers and footers.
#[derive(Default)]
struct Flow {
    /// The text, in runs of one character formatting; paragraphs end with `\n`.
    spans: Vec<(String, Chars)>,
    /// The formatting of each paragraph that has ended.
    paras: Vec<Para>,
    /// The formatting of the paragraph being read, as at its last character or paragraph
    /// formatting word.
    last: Para,
    /// A cell just ended: a tab goes before the next character of its row.
    cell_tab: bool,
    /// How deep in tables that cell is.
    cell_depth: usize,
    /// The cell being read has placed text or an end of a paragraph.
    cell_text: bool,
    /// How deep in tables the last text or note placed in the cell being read is. None: there is none.
    content: Option<usize>,
    /// Where text, notes and cells were placed, as the count of ends read before each ([`merged`]) and how
    /// deep in tables it is: the last place of all, and before it the last one of each greater depth.
    placed: Vec<(usize, usize)>,
    /// The formatting of the text around the last note in the cell being read, for a cell without text.
    cell_note: Option<Chars>,
    /// The formatting at the end of the last cell that isn't covered, for the tab to a blank one. A cell
    /// that is all hidden doesn't count, and neither do hidden characters.
    cell_end: (Para, Chars),
    /// How deep in tables the last cell is whose mark is hidden, until a mark in its row that isn't.
    hidden_end: Option<usize>,
    /// The formatting at the end of the last cell when that one is covered, as visible text has it.
    covered_end: Option<(Para, Chars)>,
    /// The line whose number or bullet is still to be placed, and the text of `\listtext` or `\pntext`
    /// for it.
    line: lists::Line,
    drawn: Vec<(String, Chars)>,
    /// The automatic numbers of notes written in the text, a run and the bytes in it each, in a header
    /// or footer: by these it differs from one with the same digits typed ([`headers`]).
    numbers: Vec<(usize, Range<usize>)>,
}

impl Flow {
    /// Ends the last paragraph and drops the blank ones at the end; whether the text is blank.
    fn end(&mut self) -> bool {
        self.paras.push(self.last);
        let (blank, cut) = story_end(&self.spans, 0, 0);
        if let Some(cut) = cut {
            self.spans.truncate(cut.span + 1);
            if let Some((s, _)) = self.spans.last_mut() {
                s.truncate(cut.at);
            }
            self.paras.truncate(self.paras.len().saturating_sub(cut.breaks));
        }
        blank
    }

    /// Adds `next` from a new paragraph; both have ended or are empty.
    fn append(&mut self, next: Flow) {
        if next.spans.is_empty() {
            return;
        }
        if self.spans.is_empty() {
            *self = next;
            return;
        }
        if let Some((s, _)) = self.spans.last_mut() {
            s.push('\n');
        }
        let runs = self.spans.len();
        self.numbers.extend(next.numbers.into_iter().map(|(run, at)| (runs + run, at)));
        self.spans.extend(next.spans);
        self.paras.extend(next.paras);
    }
}

/// The note being read.
struct Note {
    /// How many groups are open around its text.
    depth: usize,
    /// A footnote (0) or an endnote (1).
    kind: usize,
    /// The place of its automatic number in the document's text, a run and a byte in it, until the
    /// number is written there.
    reference: Option<(usize, usize)>,
    /// Its automatic number, once it is counted.
    number: Option<String>,
    /// The document's text before it, and the `\pn` numberings of its paragraphs, which go on after
    /// the note.
    main: Flow,
    older: lists::Older,
    /// The tables around it, and whether deleted cells were placed there, which go on after the note.
    around: merged::Around,
    /// How deep in tables the paragraph around it is.
    table_depth: usize,
}

/// The character set a font table entry names for the 8-bit text set in its font.
#[derive(Clone, Copy, Debug, Default)]
struct FontSet {
    /// `\cpg`, when it is a code page VectorCraft reads.
    cpg: Option<u16>,
    /// `\fcharset`.
    charset: Option<i32>,
}

#[derive(Default)]
struct Reader {
    group: Group,
    stack: Vec<Group>,
    /// Groups opened past [`MAX_GROUPS`] and not yet closed.
    overflow: usize,
    /// Those of these groups whose destination is another than that of the group around them, the
    /// innermost last: which of them it is, and the destination that goes on when it ends.
    overflow_dests: Vec<(usize, Dest)>,
    /// The code page of the document's character set (`\ansi`, `\mac`, `\pc`, `\pca`).
    charset: Option<u16>,
    /// The document's code page (`\ansicpg`), when it is one VectorCraft reads.
    ansicpg: Option<u16>,
    /// Decodes the text's bytes; it holds a lead byte until its trail byte.
    decoder: TextDecoder,
    /// The characters `decoder` gives for a byte (empty between bytes).
    decoded: String,
    /// The code page and the character formatting of the last byte read.
    byte_page: u16,
    byte_chars: Chars,
    /// That byte is a lead byte whose trail byte hasn't been read.
    lead_waits: bool,
    default_font: i32,
    /// The fonts' names and character sets and, below, the color table, which the readers of the
    /// headers and footers share.
    fonts: Rc<HashMap<i32, String>>,
    font_sets: Rc<HashMap<i32, FontSet>>,
    /// The font the font table is naming.
    font: i32,
    font_name: String,
    colors: Rc<Vec<Option<[u8; 3]>>>,
    rgb: [Option<u8>; 3],
    /// Fallback characters of a `\uN` still to skip.
    skip: usize,
    /// The high surrogate of a character written as two `\uN`.
    high: Option<u16>,
    /// The covered cells of the tables in the file, or in the header or footer.
    cells: merged::Cells,
    lists: lists::FileLists,
    /// The text being read: the document's, or that of `note`.
    flow: Flow,
    note: Option<Note>,
    /// The last `\chftn` of the document's paragraph: a run of its text and a byte in it.
    reference: Option<(usize, usize)>,
    /// The footnotes and the endnotes read, and how many of each are numbered.
    notes: [Flow; 2],
    counts: [u32; 2],
    /// The bytes of note numbers in the text and the notes.
    numbers: usize,
    /// The document numbers its footnotes and its endnotes in another way than [`note_number`].
    own_numbering: [bool; 2],
    /// Notes in hidden or deleted text were left out, and ones in other notes or nested too deep.
    hidden_notes: bool,
    nested_notes: bool,
    /// The headers and footers, which are read after the document's text ([`headers`]).
    headers: Headers,
    /// The header or footer (its [`Headers::slot`]) whose text comes next.
    header: Option<usize>,
    /// The text is that of a header or footer.
    in_header: bool,
    /// Headers and footers in notes or in other ones were left out, ones for pages that none of the
    /// sections has, and ones in place of which another one shows.
    nested_headers: bool,
    unused_headers: bool,
    replaced_headers: bool,
    /// The text has tracked changes.
    revisions: bool,
    /// Page numbers, section numbers, dates or times without a result in the file were left out.
    unstored: bool,
    /// How many characters, paragraph marks, pictures and objects the text and the notes have had so
    /// far, left out or not; and whether a field had none in its result.
    items: usize,
    fields_left_out: bool,
    /// Past [`MAX_PARAGRAPHS`], [`MAX_RUNS`], the most `numbers` or the most text of list markers.
    full: bool,
}

impl Reader {
    /// Reads `bytes` up to the end of the outermost group, or until the text is `full`.
    fn read(&mut self, bytes: &[u8]) {
        let mut i = 0;
        let mut starred = false;
        while let Some(&b) = bytes.get(i) {
            if self.full {
                break;
            }
            i += 1;
            match b {
                b'{' => {
                    starred = false;
                    self.open();
                }
                b'}' => {
                    starred = false;
                    // The end of the outermost group is the end of the document.
                    if !self.close() {
                        break;
                    }
                }
                b'\\' => {
                    let Some(&next) = bytes.get(i) else { break };
                    if next.is_ascii_alphabetic() {
                        let (word, n, end) = control_word(bytes, i);
                        i = end;
                        if word == "bin" {
                            // Binary data: never text, and one character of a `\uN` fallback.
                            i = i.saturating_add(usize::try_from(n.unwrap_or(0)).unwrap_or(0)).min(bytes.len());
                            self.skip = self.skip.saturating_sub(1);
                            continue;
                        }
                        self.word(word, n, std::mem::take(&mut starred));
                        if let Some(slot) = self.header.take() {
                            // The rest of the group is a header or footer.
                            let end = group_end(bytes, i, 1).unwrap_or(bytes.len());
                            let page = self.document_page();
                            self.headers.add(slot, (i, end), page, self.group.uc);
                            i = end;
                        }
                        continue;
                    }
                    i += 1;
                    match next {
                        b'*' => starred = true,
                        b'\'' => {
                            if let Some(v) = bytes
                                .get(i..i + 2)
                                .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
                                .and_then(|h| std::str::from_utf8(h).ok())
                                .and_then(|h| u8::from_str_radix(h, 16).ok())
                            {
                                i += 2;
                                self.byte(v);
                            }
                        }
                        b'\r' | b'\n' => self.word("par", None, false),
                        b'\t' => self.put('\t'),
                        b'~' => self.put('\u{A0}'),
                        b'-' => self.put('\u{AD}'),
                        b'_' => self.put('\u{2011}'),
                        // These bytes can be the trail byte of a double-byte character.
                        b'\\' | b'{' | b'}' => self.byte(next),
                        // Other control symbols (index entries, formula characters) count as one
                        // character of a `\uN` fallback.
                        _ => self.skip = self.skip.saturating_sub(1),
                    }
                }
                // Line breaks in the file are not text.
                b'\r' | b'\n' => {}
                b'\t' => self.put('\t'),
                0..=0x1F => {}
                _ => self.byte(b),
            }
        }
    }

    /// Whether the current group is part of the text, or of the number or bullet of one of its
    /// paragraphs.
    fn in_text(&self) -> bool {
        matches!(self.group.dest, Dest::Body | Dest::List(lists::Part::Drawn))
    }

    /// Whether text in the current formatting is hidden or deleted, and so left out.
    fn left_out(&mut self) -> bool {
        // The text of a covered cell is left out without a warning.
        self.revisions |= (self.group.deleted || self.group.inserted) && !self.covered();
        self.group.deleted || self.group.chars.hidden
    }

    fn open(&mut self) {
        self.finish_bytes();
        self.skip = 0;
        if self.stack.len() >= MAX_GROUPS {
            self.overflow += 1;
        } else {
            self.stack.push(self.group);
            self.group.field = None;
            if std::mem::take(&mut self.group.upr) {
                self.group.dest = Dest::Skip;
                self.group.ansi = true;
            }
        }
    }

    /// Ends a group; false when it was the outermost one.
    fn close(&mut self) -> bool {
        self.finish_bytes();
        self.skip = 0;
        let in_fonts = self.group.dest == Dest::Fonts;
        let open = self.leave_group();
        // The last name of a font table needs no semicolon. A group that ends in the table can end
        // inside a name.
        if in_fonts && self.group.dest != Dest::Fonts {
            self.commit_font();
        }
        open
    }

    /// Goes back to the state of the group around the one that ends; false when there is none.
    fn leave_group(&mut self) -> bool {
        if self.overflow > 0 {
            if let Some((_, dest)) = self.overflow_dests.pop_if(|(group, _)| *group == self.overflow) {
                self.group.dest = dest;
            }
            self.overflow -= 1;
            return true;
        }
        self.fields_left_out |= self.group.field == Some(self.items);
        if self.note.as_ref().is_some_and(|n| n.depth == self.stack.len()) {
            self.end_note();
        }
        match self.stack.pop() {
            Some(g) => {
                let ended = std::mem::replace(&mut self.group, g).dest;
                if let Dest::List(part) = ended
                    && ended != self.group.dest
                {
                    self.end_list_part(part);
                }
                !self.stack.is_empty()
            }
            None => false,
        }
    }

    /// The rest of the current group is part of `dest`; the bytes before it are not.
    fn set_dest(&mut self, dest: Dest) {
        self.finish_bytes();
        if self.overflow > 0 && self.group.dest != dest && self.overflow_dests.last().is_none_or(|(group, _)| *group != self.overflow) {
            self.overflow_dests.push((self.overflow, self.group.dest));
        }
        self.group.dest = dest;
    }

    /// Font `n` of the font table follows.
    fn start_font(&mut self, n: i32) {
        self.finish_bytes();
        self.commit_font();
        self.font = n;
        if let Some(sets) = Rc::get_mut(&mut self.font_sets) {
            sets.remove(&n);
        }
    }

    fn commit_font(&mut self) {
        let name = std::mem::take(&mut self.font_name);
        let name = name.trim();
        // A header or footer names no fonts.
        if !name.is_empty()
            && let Some(fonts) = Rc::get_mut(&mut self.fonts).filter(|fonts| fonts.len() < MAX_TABLE)
        {
            self.lists.name_font(self.font, name);
            fonts.insert(self.font, name.to_string());
        }
    }

    fn commit_color(&mut self) {
        let rgb = std::mem::take(&mut self.rgb);
        if let Some(colors) = Rc::get_mut(&mut self.colors).filter(|colors| colors.len() < MAX_TABLE) {
            colors.push(rgb.iter().any(Option::is_some).then(|| rgb.map(|v| v.unwrap_or(0))));
        }
    }

    /// The character set of the font the font table is naming; None once the table is full, and in a
    /// header or footer.
    fn font_set(&mut self) -> Option<&mut FontSet> {
        let sets = Rc::get_mut(&mut self.font_sets)?;
        if sets.len() >= MAX_TABLE && !sets.contains_key(&self.font) {
            return None;
        }
        Some(sets.entry(self.font).or_default())
    }

    /// The code page of text whose font names none.
    fn document_page(&self) -> u16 {
        self.ansicpg.or(self.charset).unwrap_or(1252)
    }

    /// The code page of bytes read now: that of the current font (in the font table, the font being
    /// named), else the document's.
    fn code_page(&self) -> u16 {
        match self.group.dest {
            Dest::Fonts => self.font_page(self.font, true),
            _ => self.font_page(self.group.chars.font.unwrap_or(self.default_font), false),
        }
    }

    /// The code page of bytes set in font `font`, or of those of its name (`name`).
    fn font_page(&self, font: i32, name: bool) -> u16 {
        let document = self.document_page();
        let set = self.font_sets.get(&font).copied().unwrap_or_default();
        let named = set.cpg.or_else(|| match set.charset? {
            0 => (document != MAC_ROMAN_CODE_PAGE).then_some(1252),
            n => match charset_code_page(n) {
                // A symbol font's bytes number its glyphs; its name is the document's text.
                Some(SYMBOL_CODE_PAGE) => (!name).then_some(1252),
                page => page,
            },
        });
        named.unwrap_or(document)
    }

    /// Byte `b` of the file's text: skipped when it is a `\uN` fallback character.
    fn byte(&mut self, b: u8) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        self.high = None;
        if self.group.dest == Dest::Skip {
            return;
        }
        let page = self.code_page();
        if let Dest::List(part) = self.group.dest
            && self.list_byte(part, b, page)
        {
            return;
        }
        // A digit is no trail byte. In code page 936 the decoder would hold it with the lead byte, as
        // the start of a four-byte GB 18030 character.
        if page != self.byte_page || self.lead_waits && b.is_ascii_digit() {
            self.finish_bytes();
        }
        self.byte_page = page;
        let lead = std::mem::replace(&mut self.byte_chars, self.group.chars);
        self.decode(lead, |decoder, out| decoder.byte(b, page, out));
    }

    /// Ends the bytes read so far: a lead byte still waiting for its trail byte is U+FFFD, in the
    /// character formatting the lead byte was read in.
    fn finish_bytes(&mut self) {
        let chars = std::mem::replace(&mut self.group.chars, self.byte_chars);
        self.decode(self.byte_chars, TextDecoder::finish);
        self.group.chars = chars;
        self.lead_waits = false;
    }

    /// Adds the characters `read` takes from the decoder to the current destination. When a byte
    /// is not the trail byte of the lead byte before it, U+FFFD comes first, in the lead byte's
    /// formatting `lead`, and then the byte's own character, if it has one.
    fn decode(&mut self, lead: Chars, read: impl FnOnce(&mut TextDecoder, &mut String)) {
        let mut decoded = std::mem::take(&mut self.decoded);
        read(&mut self.decoder, &mut decoded);
        let mut own = decoded.as_str();
        // A byte that gives no character is a lead byte.
        let waited = std::mem::replace(&mut self.lead_waits, own.is_empty());
        if let Some(rest) = own.strip_prefix(char::REPLACEMENT_CHARACTER).filter(|_| waited) {
            let chars = std::mem::replace(&mut self.group.chars, lead);
            self.character(char::REPLACEMENT_CHARACTER);
            self.group.chars = chars;
            own = rest;
        }
        for c in own.chars() {
            self.character(c);
        }
        decoded.clear();
        self.decoded = decoded;
    }

    /// Character `c` read from the file: skipped when it is a `\uN` fallback character.
    fn put(&mut self, c: char) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        self.high = None;
        self.text(c);
    }

    /// Character `c`, which a control word or symbol stands for, after the bytes before it.
    fn text(&mut self, c: char) {
        self.finish_bytes();
        self.character(c);
    }

    /// Character `c` in the current destination.
    fn character(&mut self, c: char) {
        let dest = self.group.dest;
        self.items += usize::from(self.in_text());
        match dest {
            // A line feed written as an escape: each `\n` of the text ends a paragraph.
            Dest::Body if c == '\n' => self.end_paragraph("par"),
            Dest::Body if self.left_out() || c == '\r' || self.covered() => {}
            Dest::Body => {
                self.cell_tab();
                self.begin_line();
                self.push(c);
            }
            Dest::List(part) => self.list_text(part, c),
            Dest::Fonts if c == ';' => self.commit_font(),
            Dest::Fonts if self.font_name.len() < MAX_NAME => self.font_name.push(c),
            Dest::Colors if c == ';' => self.commit_color(),
            Dest::Fonts | Dest::Colors | Dest::NestedRow | Dest::Skip => {}
        }
    }

    /// Writes the tab after a cell that has just ended. A line that a note began before it starts after
    /// it.
    fn cell_tab(&mut self) {
        if std::mem::take(&mut self.flow.cell_tab) {
            let empty = self.flow.line.is_at(self.end());
            self.push('\t');
            if empty {
                self.flow.line.start_at(self.end());
            }
        }
    }

    /// Adds `c` to the text being read in the current character formatting.
    fn push(&mut self, c: char) {
        if let Some(s) = self.span() {
            s.push(c);
        }
        // The end of a paragraph before the table isn't in a cell.
        self.flow.cell_text = c != '\n' || self.flow.last.table;
        if self.flow.cell_text {
            self.place_content(self.table_depth());
        } else {
            (self.flow.cell_note, self.flow.content) = (None, None);
        }
    }

    /// The last run of the text being read, a new one when the formatting has changed. None past
    /// [`MAX_RUNS`] for each chunk.
    fn span(&mut self) -> Option<&mut String> {
        let chars = self.group.chars;
        if self.flow.spans.last().is_none_or(|(_, f)| *f != chars) {
            if past(self.total(|f| f.spans.len()) + 1, MAX_RUNS) {
                self.full = true;
                return None;
            }
            self.flow.spans.push((String::new(), chars));
        }
        self.flow.last = self.group.para;
        self.flow.spans.last_mut().map(|(s, _)| s)
    }

    /// The sum of `count` over the document's text and the notes read so far.
    fn total(&self, count: fn(&Flow) -> usize) -> usize {
        let main = self.note.as_ref().map(|n| &n.main);
        self.notes.iter().chain(main).chain([&self.flow]).map(count).sum()
    }

    /// Ends the paragraph being read at control word `w`. A hidden or deleted mark ends none: the next
    /// paragraph goes on in the same line.
    fn end_paragraph(&mut self, w: &str) {
        self.finish_bytes();
        if !self.in_text() {
            return;
        }
        self.items += 1;
        let left_out = self.left_out();
        if self.group.dest != Dest::Body {
            return;
        }
        self.place_mark(w, left_out);
        if matches!(w, "par" | "sect") {
            self.end_tables();
        }
    }

    /// Ends the paragraph at control word `w`, whose mark is hidden or deleted when `left_out`, in the text
    /// that is placed.
    fn place_mark(&mut self, w: &str, left_out: bool) {
        // Hidden or deleted text, and that of a covered cell, ends its section too.
        let ends_section = w == "sect" && self.note.is_none();
        let covered = self.covered();
        if left_out || covered {
            if w != "line" && !covered {
                self.join_line();
            }
            if ends_section {
                self.lists.end_section();
            }
            return;
        }
        self.reference = None;
        if past(self.total(|f| f.paras.len()) + 1, MAX_PARAGRAPHS) {
            self.full = true;
            return;
        }
        // A blank paragraph or line at the start of a cell follows the tab after the cell before it.
        if self.group.para.table && matches!(w, "par" | "line" | "sect") {
            self.cell_tab();
        }
        let para = self.end_line(w);
        if ends_section {
            self.lists.end_section();
        }
        self.flow.cell_tab = false;
        self.flow.paras.push(para);
        self.push('\n');
    }

    /// `\footnote`: the rest of the group is a note, in the default formatting.
    fn open_note(&mut self) {
        self.finish_bytes();
        let hidden = self.left_out();
        let nested = self.note.is_some() || self.overflow > 0;
        // A note in a covered cell is read for the cells in it, but places nothing and has no warning.
        let covered = self.covered();
        self.hidden_notes |= hidden && !covered;
        self.nested_notes |= nested && !hidden && !covered;
        // A number before a note that is left out is not that of the next one.
        let reference = self.reference.take().filter(|_| !covered);
        if hidden || nested {
            self.set_dest(Dest::Skip);
            return;
        }
        let around = std::mem::take(&mut self.group.chars);
        let table_depth = self.table_depth();
        self.group.para = Para::default();
        // The note is part of its line, whose number or bullet is placed though it has no other text.
        if !covered {
            self.begin_line();
            self.flow.cell_note = Some(around);
        }
        self.note = Some(Note {
            depth: self.stack.len(),
            kind: 0,
            reference,
            number: None,
            main: std::mem::take(&mut self.flow),
            older: self.lists.start_note(),
            around: self.cells.start_note(),
            table_depth,
        });
    }

    /// `\chftn`: the place of a note's automatic number, in the note or in the document's text
    /// before it.
    fn note_mark(&mut self) {
        self.finish_bytes();
        if self.group.dest != Dest::Body || self.left_out() || self.covered() {
            return;
        }
        if self.note.is_some() {
            let number = self.number();
            self.count_bytes(&number);
            number.chars().for_each(|c| self.text(c));
            if self.in_header
                && let Some((s, _)) = self.flow.spans.last()
            {
                let at = s.len().saturating_sub(number.len())..s.len();
                self.flow.numbers.push((self.flow.spans.len().saturating_sub(1), at));
            }
            return;
        }
        self.cell_tab();
        self.begin_line();
        let at = self.span().map(|s| s.len());
        self.flow.cell_text = true;
        self.place_content(self.table_depth());
        self.reference = self.flow.spans.len().checked_sub(1).zip(at);
    }

    /// The automatic number of the note being read, which is counted and written at its reference
    /// the first time.
    fn number(&mut self) -> String {
        let Some(note) = &mut self.note else { return String::new() };
        if let Some(number) = &note.number {
            return number.clone();
        }
        let Some(count) = self.counts.get_mut(note.kind) else { return String::new() };
        *count += 1;
        let number = note_number(note.kind, *count);
        note.number = Some(number.clone());
        if let Some((span, at)) = note.reference.take()
            && let Some((s, _)) = note.main.spans.get_mut(span)
        {
            s.insert_str(at, &number);
            note.main.line.number_inserted((span, at), number.len());
            if self.in_header {
                note.main.numbers.push((span, at..at + number.len()));
            }
            self.count_bytes(&number);
        }
        number
    }

    /// Counts the bytes of `number`, written once, toward the most.
    fn count_bytes(&mut self, number: &str) {
        self.numbers += number.len();
        self.full |= past(self.numbers, text::MAX_TEXT);
    }

    /// Ends the note being read, if any, and goes on with the document's text. A blank note places
    /// nothing but its number.
    fn end_note(&mut self) {
        if self.note.as_ref().is_some_and(|n| n.reference.is_some()) {
            self.number();
        }
        if self.note.is_some() && !self.full {
            self.flow.last = self.end_text();
        }
        let Some(note) = self.note.take() else { return };
        self.lists.end_note(note.older);
        let mut text = std::mem::replace(&mut self.flow, note.main);
        let blank = text.end();
        self.cells.end_note(note.around, blank);
        if blank {
            return;
        }
        self.place_content(note.table_depth);
        if let Some(notes) = self.notes.get_mut(note.kind) {
            notes.append(text);
        }
        self.full |= past(self.total(|f| f.paras.len()), MAX_PARAGRAPHS);
    }

    /// Unicode character (or UTF-16 code unit) `n`, a negative `n` standing for `n + 65536`.
    fn unicode(&mut self, n: i32) {
        self.finish_bytes();
        let unit = n.rem_euclid(0x10000) as u16;
        match (self.high.take(), unit) {
            (Some(high), 0xDC00..=0xDFFF) => {
                if let Some(Ok(c)) = char::decode_utf16([high, unit]).next() {
                    self.text(c);
                }
            }
            (_, 0xD800..=0xDBFF) => self.high = Some(unit),
            (_, 0xDC00..=0xDFFF) => {}
            (_, unit) => {
                if let Some(c) = char::from_u32(u32::from(unit)) {
                    self.text(c);
                }
            }
        }
        self.skip = self.group.uc;
    }

    /// The text after this point is hidden (`\v`) or not, and deleted (`\deleted`) or not. A lead
    /// byte waiting for its trail byte ends with the text before a change, so no character is part
    /// left out and part placed.
    fn set_left_out(&mut self, hidden: bool, deleted: bool) {
        if (self.group.chars.hidden, self.group.deleted) != (hidden, deleted) {
            self.finish_bytes();
            self.group.chars.hidden = hidden;
            self.group.deleted = deleted;
        }
    }

    /// Control word `w` with parameter `n`; `starred` when `\*` came before it.
    fn word(&mut self, w: &str, n: Option<i32>, starred: bool) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if w != "u" {
            self.high = None;
        }
        // The Unicode group of a `\upr` group is read in place of its ANSI group.
        if w == "ud"
            && self.overflow == 0
            && let Some(parent) = self.stack.last().filter(|g| g.upr)
        {
            self.group.dest = parent.dest;
            self.group.ansi = parent.ansi;
            return;
        }
        if self.list_word(w, n, starred) || self.table_word(w, n, starred) {
            return;
        }
        if self.in_text()
            && matches!(w, "pict" | "shppict" | "object" | "shp" | "chftn" | "chpgn" | "sectnum" | "chdate" | "chdpl" | "chdpa" | "chtime")
        {
            self.items += 1;
        }
        // An ignorable destination (`\*`): VectorCraft reads none of the others but notes, which some
        // writers mark so.
        if starred && w != "footnote" {
            self.set_dest(Dest::Skip);
            return;
        }
        if self.group.dest == Dest::Skip {
            // A number before a note that is left out is not that of the next one, but a note in the
            // ANSI group of a `\upr` group is read from the Unicode one.
            if w == "footnote" && !self.group.ansi {
                self.reference = None;
            }
            return;
        }
        // `\b`, `\b1`: on; `\b0`: off.
        let on = n != Some(0);
        let v = n.unwrap_or(0);
        let para = self.group.para;
        let c = &mut self.group.chars;
        let p = &mut self.group.para;
        match w {
            "fonttbl" => self.set_dest(Dest::Fonts),
            "colortbl" => self.set_dest(Dest::Colors),
            "upr" => self.group.upr = true,
            "field" if self.group.dest == Dest::Body && self.overflow == 0 => {
                self.finish_bytes();
                self.group.field = (!self.left_out() && !self.covered()).then_some(self.items);
            }
            "footnote" if self.group.dest == Dest::Body => self.open_note(),
            // An endnote, unless the note has its number already.
            "ftnalt" => {
                if let Some(note) = self.note.as_mut().filter(|n| n.number.is_none()) {
                    note.kind = 1;
                }
            }
            "chftn" => self.note_mark(),
            "header" | "headerl" | "headerr" | "headerf" | "footer" | "footerl" | "footerr" | "footerf" if self.group.dest == Dest::Body => {
                if self.note.is_some() || self.in_header {
                    self.nested_headers |= !self.covered();
                    self.set_dest(Dest::Skip);
                } else {
                    self.header = Headers::slot(w);
                }
            }
            "facingp" => self.headers.facing = true,
            // Formatting of the section, which a note doesn't have.
            "titlepg" if self.note.is_none() => self.headers.title_page = true,
            "sectd" if self.note.is_none() => self.headers.title_page = false,
            "stylesheet" | "info" | "pict" | "object" | "shp" | "nonshppict" | "header" | "headerl" | "headerr" | "headerf" | "footer"
            | "footerl" | "footerr" | "footerf" | "footnote" | "annotation" | "fldinst" | "pn" | "listtable" | "listoverridetable" | "revtbl"
            | "rsidtbl" | "filetbl" | "bkmkstart" | "bkmkend" | "xe" | "tc" | "txe" | "template" | "ftnsep" | "ftnsepc" | "ftncn" | "aftnsep"
            | "aftnsepc" | "aftncn" | "nonesttables" => self.set_dest(Dest::Skip),
            "ansi" => self.charset = Some(1252),
            "mac" => self.charset = Some(MAC_ROMAN_CODE_PAGE),
            "pc" => self.charset = Some(437),
            "pca" => self.charset = Some(850),
            "ansicpg" => self.ansicpg = readable_page(v).or(self.ansicpg),
            "deff" => self.default_font = v,
            // Destinations of a font that are not its name, also when no `\*` marks them.
            "panose" | "falt" | "fname" | "fontemb" | "fontfile" if self.group.dest == Dest::Fonts => self.set_dest(Dest::Skip),
            "f" if self.group.dest == Dest::Fonts => self.start_font(v),
            "fcharset" if self.group.dest == Dest::Fonts => {
                if let Some(set) = self.font_set() {
                    set.charset = Some(v);
                }
            }
            "cpg" if self.group.dest == Dest::Fonts => {
                if let Some(set) = self.font_set() {
                    set.cpg = readable_page(v);
                }
            }
            "f" => c.font = Some(v),
            "red" | "green" | "blue" if self.group.dest == Dest::Colors => {
                let i = match w {
                    "red" => 0,
                    "green" => 1,
                    _ => 2,
                };
                if let Some(slot) = self.rgb.get_mut(i) {
                    *slot = Some(v.clamp(0, 255) as u8);
                }
            }
            "uc" => self.group.uc = usize::try_from(v).unwrap_or(0),
            "u" => self.unicode(v),
            "par" | "line" | "row" | "nestrow" => self.end_paragraph(w),
            "sect" => {
                // Hidden or deleted text ends its section too.
                if self.group.dest == Dest::Body && self.note.is_none() {
                    self.headers.end_section();
                }
                self.end_paragraph(w);
            }
            "chpgn" | "sectnum" | "chdate" | "chdpl" | "chdpa" | "chtime" => {
                self.unstored |= self.in_text() && !self.left_out() && !self.covered();
            }
            "tab" => self.text('\t'),
            "emdash" => self.text('\u{2014}'),
            "endash" => self.text('\u{2013}'),
            "bullet" => self.text('\u{2022}'),
            "lquote" => self.text('\u{2018}'),
            "rquote" => self.text('\u{2019}'),
            "ldblquote" => self.text('\u{201C}'),
            "rdblquote" => self.text('\u{201D}'),
            "emspace" => self.text('\u{2003}'),
            "enspace" => self.text('\u{2002}'),
            "qmspace" => self.text('\u{2005}'),
            "zwj" => self.text('\u{200D}'),
            "zwnj" => self.text('\u{200C}'),
            "ltrmark" => self.text('\u{200E}'),
            "rtlmark" => self.text('\u{200F}'),
            "plain" => {
                self.set_left_out(false, false);
                self.group.chars = Chars::default();
                self.group.inserted = false;
                self.group.plain = Some(self.cells.ended);
            }
            "deleted" => self.set_left_out(self.group.chars.hidden, on),
            "revised" => self.group.inserted = on,
            "fs" => c.half_points = n.unwrap_or(24),
            "b" => c.bold = on,
            "i" => c.italic = on,
            "ul" | "uld" | "uldash" | "uldashd" | "uldashdd" | "uldb" | "ulhwave" | "ulldash" | "ulth" | "ulthd" | "ulthdash" | "ulthdashd"
            | "ulthdashdd" | "ulthldash" | "ululdbwave" | "ulw" | "ulwave" => c.underline = on,
            "ulnone" => c.underline = false,
            "strike" | "striked" => c.strike = on,
            "caps" => c.caps = on,
            "scaps" => c.small_caps = on,
            "super" => c.script = Script::Super,
            "sub" => c.script = Script::Sub,
            "nosupersub" => c.script = Script::Normal,
            "up" => c.shift = n.unwrap_or(6),
            "dn" => c.shift = n.unwrap_or(6).saturating_neg(),
            "cf" => c.color = v,
            "v" => self.set_left_out(on, self.group.deleted),
            "pard" => {
                *p = Para::default();
                self.group.pard = Some(self.cells.ended);
            }
            "ql" => p.justify = Justify::Left,
            "qc" => p.justify = Justify::Center,
            "qr" => p.justify = Justify::Right,
            "qj" => p.justify = Justify::JustifyLeft,
            "qd" => p.justify = Justify::JustifyAll,
            "li" => p.left = Some(v),
            "ri" => p.right = Some(v),
            "fi" => p.first = Some(v),
            "ls" => p.ls = v,
            "ilvl" => p.ilvl = v,
            "intbl" => p.table = true,
            "itap" => (p.table, p.itap) = (v > 0, v),
            "sb" => p.before = v,
            "sa" => p.after = v,
            "rtlpar" => p.rtl = Some(true),
            "ltrpar" => p.rtl = Some(false),
            _ => {
                if let Some(own) = numbered_kind(w, n.unwrap_or(1)).and_then(|kind| self.own_numbering.get_mut(kind)) {
                    *own = true;
                }
            }
        }
        // Paragraph formatting after a paragraph's last character still applies to it.
        if self.group.para != para && self.group.dest == Dest::Body && !self.covered() {
            self.flow.last = self.group.para;
        }
    }

    /// The character attributes of formatting `c`.
    fn style(&self, c: &Chars) -> CharStyle {
        let mut s = CharStyle::default();
        if let Some(name) = self.fonts.get(&c.font.unwrap_or(self.default_font)) {
            s.font_family.clone_from(name);
        }
        s.font_style = match (c.bold, c.italic) {
            (true, true) => "Bold Italic",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (false, false) => "Regular",
        }
        .into();
        s.size = (f64::from(c.half_points) / 2.0).clamp(0.1, 1296.0);
        s.baseline_shift = (f64::from(c.shift) / 2.0).clamp(-1296.0, 1296.0);
        if let Some(Some([r, g, b])) = usize::try_from(c.color).ok().and_then(|i| self.colors.get(i)) {
            s.fill = Paint::solid(vectorcraft_color::Color::rgb8(*r, *g, *b));
        }
        s.underline = c.underline;
        s.strikethrough = c.strike;
        s.all_caps = c.caps;
        // Document Setup's proportions replace these when the type is placed.
        s.small_caps = c.small_caps.then_some(70.0);
        s.position = match c.script {
            Script::Normal => CharPosition::Normal,
            Script::Super => CharPosition::Superscript(ScriptMetrics::DEFAULT),
            Script::Sub => CharPosition::Subscript(ScriptMetrics::DEFAULT),
        };
        s
    }

    /// Ends the text, and the note and the fields that a file cut short leaves open in it.
    fn end_reading(&mut self) {
        self.finish_bytes();
        let last = self.stack.iter().chain([&self.group]).filter_map(|g| g.field).max();
        self.fields_left_out |= last == Some(self.items);
        self.end_note();
        if !self.full {
            self.flow.last = self.end_text();
        }
    }

    /// The document's text, then its footnotes and endnotes, then the headers and footers of the
    /// file's `bytes`, without blank paragraphs at the end of each, with each paragraph's attributes
    /// and the warnings [`import`] gives.
    fn finish(mut self, bytes: &[u8], cmd: &str) -> Result<(Story, Vec<String>)> {
        let too_many = || {
            bad(
                cmd,
                format!(
                    "the RTF file has too many paragraphs or formatting changes to place as type (at most {} paragraphs and {} runs)",
                    limits::count(MAX_PARAGRAPHS),
                    limits::count(MAX_RUNS)
                ),
            )
        };
        self.end_reading();
        let headers = if self.full { Flow::default() } else { self.place_headers(bytes) };
        let most = limits::count(text::MAX_TEXT) >> 20;
        if self.lists.too_long {
            return Err(bad(cmd, format!("the RTF file's list numbers and bullets are too much text to place as type (at most {most} MB)")));
        }
        if past(self.numbers, text::MAX_TEXT) {
            return Err(bad(cmd, format!("the RTF file has too many note numbers to place as type (at most {most} MB)")));
        }
        if self.full {
            return Err(too_many());
        }
        let mut story = std::mem::take(&mut self.flow);
        let mut blank = story.end();
        let headers_placed = !headers.spans.is_empty();
        for next in std::mem::take(&mut self.notes).into_iter().chain([headers]).filter(|f| !f.spans.is_empty()) {
            // Notes, headers and footers take the place of text that is blank.
            if std::mem::take(&mut blank) {
                story = next;
            } else {
                story.append(next);
            }
        }
        if past(story.paras.len(), MAX_PARAGRAPHS) || past(story.spans.len(), MAX_RUNS) {
            return Err(too_many());
        }
        let all: String = story.spans.iter().map(|(s, _)| s.as_str()).collect();
        let right = settle(&all, &story.spans, story.paras.iter_mut().map(|p| (&mut p.list, p.marker_tab, p.right_marker)));
        let right_markers = right.into_iter().map(|(i, text, chars)| (i, TextRun::new(text, self.style(&chars)))).collect();
        let mut runs: Vec<TextRun> = vec![];
        for (s, chars) in story.spans.iter().filter(|(s, _)| !s.is_empty()) {
            let style = self.style(chars);
            match runs.last_mut() {
                Some(r) if r.style == style => r.text.push_str(s),
                _ => runs.push(TextRun::new(s.as_str(), style)),
            }
        }
        let points = |v: f64| (v / 20.0).clamp(-1296.0, 1296.0);
        let paras = story
            .paras
            .iter()
            .map(|p| {
                let rtl = p.rtl == Some(true);
                let [left, right, first] = [p.left, p.right, p.first].map(|v| f64::from(v.unwrap_or(0)));
                // A right-to-left list paragraph measures its left indent from the right.
                let (left, right) = if rtl && p.list.is_some() { (right, left) } else { (left, right) };
                // The layout adds the indent of the paragraph's list level to its left indent.
                let left = left - p.list.map_or(0.0, |l| 20.0 * l.level_indent());
                ParaStyle {
                    list: p.list,
                    tabs: marker_stop(p.marker_tab, first, left).into_iter().collect(),
                    // `\qj` in an `\rtlpar` paragraph justifies it with its last line on the right.
                    justify: match p.justify {
                        Justify::JustifyLeft if rtl => Justify::JustifyRight,
                        j => j,
                    },
                    left_indent: points(left),
                    right_indent: points(right),
                    first_line_indent: points(first),
                    space_before: points(f64::from(p.before)),
                    space_after: points(f64::from(p.after)),
                    direction: p.rtl.map(|rtl| if rtl { ParaDirection::RightToLeft } else { ParaDirection::LeftToRight }),
                    ..ParaStyle::default()
                }
            })
            .collect();
        let mut warnings = self.lists.warnings();
        if self.revisions {
            warnings.push("the RTF file's tracked changes were accepted: deleted text was left out and inserted text kept".to_string());
        }
        if self.cells.kept_deleted || self.cells.kept_in_notes {
            warnings.push("the RTF file's deleted table cells were placed in rows with more or fewer cells than their definitions".to_string());
        }
        for (kind, name) in NOTE_NAMES.iter().enumerate() {
            if self.own_numbering.get(kind) == Some(&true) && self.counts.get(kind).is_some_and(|n| *n > 0) {
                warnings.push(format!("the RTF file's own numbering of its {name} was left out: they are numbered from {}", note_number(kind, 1)));
            }
        }
        if self.hidden_notes {
            warnings.push("the RTF file's notes in hidden or deleted text were left out".to_string());
        }
        if self.nested_notes {
            warnings.push(format!("the RTF file's notes in other notes or in groups nested more than {MAX_GROUPS} deep were left out"));
        }
        for (seen, warning) in [
            (headers_placed, "headers and footers were placed after its text, each one once"),
            (self.unused_headers, "headers and footers for first or even pages that no section uses were left out"),
            (self.replaced_headers, "headers and footers in place of which another one of the same section shows were left out"),
            (self.nested_headers, "headers and footers in its notes or in other headers and footers were left out"),
            (self.unstored, "page numbers, section numbers, dates and times without a stored result were left out"),
            (self.fields_left_out, "fields without a result were left out"),
        ] {
            if seen {
                warnings.push(format!("the RTF file's {warning}"));
            }
        }
        Ok((Story { runs, paras, right_markers, pictures: Default::default(), one_chunk: limits::count(1) == 1 }, warnings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rtf: &str) -> Story {
        import(rtf.as_bytes(), "file.place").unwrap().0
    }

    /// The text of an RTF document holding `body`, and the warnings.
    fn placed(body: &str) -> (String, Vec<String>) {
        let (story, warnings) = import(format!("{{\\rtf1\\ansi {body}}}").as_bytes(), "file.place").unwrap();
        assert_eq!(story.paras.len(), text_of(&story).split('\n').count(), "a paragraph's attributes for each paragraph: {body}");
        (text_of(&story), warnings)
    }

    fn text_of(s: &Story) -> String {
        s.runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// A file of two chunks may have twice the paragraphs of one, when there is the memory for them.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_longer_file_may_have_more_paragraphs() {
        use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};

        let body = "a\\par ".repeat(MAX_PARAGRAPHS + 1);
        let read = |skipped: usize, free: u64| {
            let rtf = format!("{{\\rtf1{{\\*\\skipped {}}}{body}end}}", "x".repeat(skipped));
            with_free(Some(free), None, || import(rtf.as_bytes(), "test")).map(|(story, _)| story.paras.len()).map_err(|e| e.to_string())
        };
        let refused = read(0, 1 << 40).unwrap_err();
        assert!(refused.contains("at most 100000 paragraphs"), "{refused}");
        assert_eq!(read(text::MAX_TEXT, 1 << 40), Ok(MAX_PARAGRAPHS + 2));
        // The second is enough for the file, but not for the paragraphs of its second chunk.
        for free in [0, SPARE_MEMORY + (64 << 20)] {
            assert_eq!(read(text::MAX_TEXT, free), Err(SourceError::Memory.to_string()), "{free}");
        }
    }

    #[test]
    fn unicode_escapes_skip_their_fallback_characters() {
        // `\u` then 8364: the euro sign.
        let s = read(concat!(r"{\rtf1\ansi\uc1 caf\u233?\uc2 \u", "8364", r"\'80\'80 \uc1\u-10179?\u-8704? end\'93q\'94}"));
        assert_eq!(text_of(&s), "café€ 😀 end“q”");
        assert_eq!(text_of(&read(r"{\rtf1\uc1\u233\bin1 ?X}")), "éX", "binary data is one fallback character");
        let mac = read(r"{\rtf1\mac \'8e\'ca\'a5\'db\'de}");
        assert_eq!(text_of(&mac), "é\u{a0}•€ﬁ", "Mac Roman");
    }

    #[test]
    fn escaped_bytes_read_in_the_documents_code_page() {
        for (rtf, text) in [
            (r"{\rtf1\ansi\ansicpg1251 \'c8\'ec\'ff}", "Имя"),
            (r"{\rtf1\ansi\ansicpg1250 \'a3\'f3\'9f}", "Łóź"),
            (r"{\rtf1\ansi\ansicpg932 \'93\'fa\'96\'7b A}", "日本 A"),
            (r"{\rtf1\ansi\ansicpg936 \'d6\'d0\'ce\'c4}", "中文"),
            (r"{\rtf1\ansi\ansicpg949 \'c7\'d1\'b1\'db}", "한글"),
            (r"{\rtf1\ansi\ansicpg950 \'a4\'a4\'a4\'e5}", "中文"),
            (r"{\rtf1\pc \'82}", "é"),
            (r"{\rtf1\pca \'9b}", "ø"),
            (r"{\rtf1\mac\ansicpg1252 \'e9}", "é"),
        ] {
            assert_eq!(text_of(&read(rtf)), text, "{rtf}");
        }
    }

    #[test]
    fn escaped_bytes_read_in_their_fonts_code_page() {
        let s = read(concat!(
            r"{\rtf1\ansi\ansicpg1251\deff0{\fonttbl{\f0\fcharset204 Arial;}{\f1\fcharset0 Times;}{\f2\fcharset238 Pragmatica;}",
            r"{\f3\fcharset128 \'82\'6c\'82\'72;}{\f4\cpg1253\fcharset204 Greek;}{\f5 Plain;}{\f6\fcharset2 Symbol;}{\f7\fcharset1 Any;}}",
            r"\'c8{\f1\'e9}{\f2\'a3}{\f3\'93\'fa}{\f4\'c1}{\f5\'c8}{\f6\'b7}{\f7\'c8}\f1\'e9\plain\'c8}"
        ));
        assert_eq!(text_of(&s), "ИéŁ日\u{391}И·ИéИ");
        let name = s.runs.iter().find(|r| r.text == "日").map(|r| r.style.font_family.as_str());
        assert_eq!(name, Some("ＭＳ"), "a font's name reads in its own code page");
        // The default font's code page applies without a `\f`, over the document's.
        assert_eq!(text_of(&read(r"{\rtf1\ansi\ansicpg1252\deff3{\fonttbl{\f3\fcharset161 G;}}\'c1}")), "\u{391}");
        // Vietnamese (code page 1258) and PC (437) fonts.
        let s = read(r"{\rtf1\ansi{\fonttbl{\f0\fcharset163 V;}{\f1\fcharset254 P;}}\'d0{\f1\'9b}}");
        assert_eq!(text_of(&s), "\u{110}\u{A2}");
        let mac = read(r"{\rtf1\mac{\fonttbl{\f0\fcharset0 Geneva;}{\f1\fcharset77 Monaco;}{\f2\fcharset204 C;}}\'8e{\f1\'8e}{\f2\'c8}}");
        assert_eq!(text_of(&mac), "ééИ", "a Mac Roman document's western fonts");
    }

    #[test]
    fn a_double_byte_character_spans_two_escapes() {
        for (body, text) in [
            (r"\'93\'fa", "日"),
            ("\\'93\r\n\\'fa", "日"),
            (r"\'93\b\'fa", "日"),
            // Trail bytes 5C and 7B, as an escape and as an escaped backslash or brace.
            (r"\'95\'5c\'95\\\'96\{", "表表本"),
            // A character's two fallback bytes.
            (r"\uc2\u26085\'93\'fa!", "日!"),
            // A lead byte that its group, a skipped destination, a paragraph, a cell or another character cuts off.
            (r"{\'93}A", "\u{FFFD}A"),
            (r"{\'93\pict 00}A", "\u{FFFD}A"),
            (r"{\'93\*\zz x}A", "\u{FFFD}A"),
            (r"\'93\par A", "\u{FFFD}\nA"),
            (r"\'93\cell A", "\u{FFFD}\tA"),
            (r"a\cell\'93\row b", "a\t\u{FFFD}\nb"),
            (r"\'93\tab A", "\u{FFFD}\tA"),
            (r"\'93\~A", "\u{FFFD}\u{A0}A"),
            (r"\uc0\'93\u233 A", "\u{FFFD}éA"),
            // Text that becomes hidden or visible cuts a lead byte off too, and a hidden one is not text.
            (r"\v\'93\v0 ABC", "ABC"),
            (r"\v\'93\plain ABC", "ABC"),
            (r"\'93\v\'fa\v0 A", "\u{FFFD}A"),
            // `\v0` and `\plain` in visible text do not.
            (r"\'93\v0\'fa\'93\plain\'fa", "日日"),
            // Deleted text does as hidden text does.
            (r"\deleted\'93\deleted0 ABC", "ABC"),
            (r"\deleted\'93\plain ABC", "ABC"),
            (r"\'93\deleted\'fa\deleted0 A", "\u{FFFD}A"),
            (r"\'93\deleted0\'fa", "日"),
            // A list item's bullet, which its hidden paragraph mark leaves out, and text before one,
            // whose line it starts.
            (r"{\listtext\'93}{\v\par}A", "A"),
            (r"{\'93\listtext x}{\v\par}A", "x\u{FFFD}A"),
        ] {
            assert_eq!(text_of(&read(&format!(r"{{\rtf1\ansi\ansicpg932 {body}}}"))), text, "{body}");
        }
        assert_eq!(text_of(&read(r"{\rtf1\ansicpg932 A\'93")), "A\u{FFFD}", "the end of the file");
        // Bytes written as they are, without escapes.
        let raw = import(b"{\\rtf1\\ansicpg932 \x93\xFA\x96\\'7b}", "file.place").unwrap().0;
        assert_eq!(text_of(&raw), "日本");
    }

    #[test]
    fn a_cut_off_lead_byte_keeps_its_formatting() {
        // Fonts J and K are Japanese, W is Western.
        for (body, runs) in [
            (r"\'93\f1 A", &[("\u{FFFD}", "J"), ("A", "W")][..]),
            (r"\'93\f1\'e9", &[("\u{FFFD}", "J"), ("é", "W")]),
            (r"\'93\f1\par A", &[("\u{FFFD}", "J"), ("\nA", "W")]),
            (r"{\'93\f1}\f1 A", &[("\u{FFFD}", "J"), ("A", "W")]),
            (r"\'93\f1", &[("\u{FFFD}", "J")]),
            // A byte of the same code page that is not a trail byte.
            (r"\'93\f2 !", &[("\u{FFFD}", "J"), ("!", "K")]),
            (r"\deff1\f0\'93\plain A", &[("\u{FFFD}", "J"), ("A", "W")]),
            // The default font is the whole document's.
            (r"\'93\deff1 A", &[("\u{FFFD}A", "W")]),
            // A font in the same code page, or none of its bytes, does not cut a lead byte off.
            (r"\'93\f2\'fa", &[("日", "K")]),
            (r"\'93\f1\f0\'fa", &[("日", "J")]),
        ] {
            let s = read(&format!(r"{{\rtf1\ansi\deff0{{\fonttbl{{\f0\cpg932 J;}}{{\f1\cpg1252 W;}}{{\f2\cpg932 K;}}}}{body}}}"));
            let read: Vec<_> = s.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str())).collect();
            assert_eq!(read, runs, "{body}");
        }
        for (body, runs) in [
            (r"932 \'93\b\par A", [("\u{FFFD}", "Regular"), ("\nA", "Bold")]),
            // In Big5, A4 81 is one U+FFFD, and so is FF, which is no lead byte.
            (r"950 \'a4\b\'81 X", [("\u{FFFD}", "Regular"), (" X", "Bold")]),
            (r"950 A\b\'ff X", [("A", "Regular"), ("\u{FFFD} X", "Bold")]),
            // In GBK, a digit after a lead byte is a character of its own.
            (r"936 \'d6\b 0A", [("\u{FFFD}", "Regular"), ("0A", "Bold")]),
            (r"936 \'d6\b 0", [("\u{FFFD}", "Regular"), ("0", "Bold")]),
        ] {
            let s = read(&format!(r"{{\rtf1\ansi\ansicpg{body}}}"));
            let read: Vec<_> = s.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
            assert_eq!(read, runs, "{body}");
        }
    }

    #[test]
    fn an_unknown_code_page_counts_as_not_named() {
        for (rtf, text) in [
            (r"{\rtf1\ansi\ansicpg9999 \'e9}", "é"),
            (r"{\rtf1\ansi\ansicpg-1252 \'e9}", "é"),
            (r"{\rtf1\mac\ansicpg9999 \'8e}", "é"),
            (r"{\rtf1\ansi\ansicpg65001 \'e9}", "é"),
            (r"{\rtf1\ansi\ansicpg1251{\fonttbl{\f0\fcharset99 A;}}\'c8}", "И"),
            // Johab, code page 1361.
            (r"{\rtf1\ansi\ansicpg1251{\fonttbl{\f0\fcharset130 A;}}\'c8}", "И"),
            (r"{\rtf1\ansi{\fonttbl{\f0\cpg9999\fcharset204 A;}}\'c8}", "И"),
        ] {
            assert_eq!(text_of(&read(rtf)), text, "{rtf}");
        }
    }

    #[test]
    fn hex_escapes_need_two_hex_digits() {
        assert_eq!(text_of(&read(r"{\rtf1\ansi A\'+1B}")), "A+1B");
        assert_eq!(text_of(&read(r"{\rtf1\ansi A\'-1B}")), "A-1B");
        assert_eq!(text_of(&read(r"{\rtf1\ansi A\'g0B}")), "Ag0B");
    }

    #[test]
    fn upr_groups_read_their_unicode_text() {
        let s = read(concat!(r"{\rtf1 a{\upr{\f0 b?}{\*\ud{\f0 c\u", "945", r"?}}}d}"));
        assert_eq!(text_of(&s), "acαd");
        let fonts = read(r"{\rtf1{\fonttbl{\upr{\f0 Ansi Name;}{\*\ud{\f0 Unicode Name;}}}}x}");
        assert_eq!(fonts.runs.first().map(|r| r.style.font_family.as_str()), Some("Unicode Name"));
    }

    #[test]
    fn destinations_that_are_not_text_are_skipped() {
        let s = read(concat!(
            r"{\rtf1{\fonttbl{\f0 Arial;}}{\*\generator Some Writer;}{\info{\title T}}{\stylesheet{\s1 Heading;}}",
            r"{\annotation H}A{\*\bkmkstart b}{\field{\*\fldinst HYPERLINK x}{\fldrslt link}}{\pict\pngblip 89504e47}\bin2 {}B}",
            "trailing"
        ));
        assert_eq!(text_of(&s), "AlinkB");
    }

    #[test]
    fn hidden_text_and_the_text_for_older_readers_are_skipped() {
        let s = read(r"{\rtf1 One{\v  hidden\par more\cell\par}\sect Two {\nonesttables flat copy}three}");
        assert_eq!(text_of(&s), "One\nTwo three");
    }

    #[test]
    fn deleted_text_is_left_out_and_inserted_text_kept() {
        let accepted = "the RTF file's tracked changes were accepted: deleted text was left out and inserted text kept";
        let notes = "the RTF file's notes in hidden or deleted text were left out";
        for (body, text, warnings) in [
            // To the end of the group, to `\deleted0` and to `\plain`.
            (r"a{\deleted\revauthdel1\revdttmdel1 b{\i c}}d", "ad", vec![accepted]),
            (r"a\deleted b\deleted0 c\deleted1 d\plain e", "ace", vec![accepted]),
            (r"a{\revised\revauth1 b}c", "abc", vec![accepted]),
            (r"a{\revised b{\deleted c}}", "ab", vec![accepted]),
            // Deleted breaks and cells, and characters written as control words.
            (r"a{\deleted\par\line\sect\tab\emdash\'e9\u233?\'0a}b\par c", "ab\nc", vec![accepted]),
            (r"\trowd a\cell{\deleted b\cell}c\cell\row", "a\tc", vec![accepted]),
            (r"a{\deleted\chpgn}", "a", vec![accepted]),
            // The end of a row; the cells on both sides of it stay apart.
            (r"a\cell b\cell{\deleted\row}c\cell d\cell\row", "a\tb\tc\td", vec![accepted]),
            // The number of a list item goes with its text and its mark, in or before the deleted text.
            (r"a\par{\deleted{\listtext\pard\plain 1.\tab}b\par}c", "a\nc", vec![accepted]),
            (r"a\par{\listtext\pard\plain 1.\tab}{\deleted b\par}{\listtext 2.\tab}c", "a\n2.\tc", vec![accepted]),
            (r"a\cell{\pntext 1.\tab}{\deleted b\par}c\cell\row", "a\tc", vec![accepted]),
            // A mark written as an escaped line feed.
            (r"{\listtext 1.\tab}{\deleted b\'0a}c", "c", vec![accepted]),
            (r"{\listtext 1.\tab}{\v b\u10?}{\listtext 2.\tab}c", "2.\tc", vec![]),
            (r"{\listtext 1.\tab}b{\deleted\'0a}{\listtext 2.\tab}c", "1.\tbc", vec![accepted]),
            // One in the number is not the item's.
            (r"{\listtext 1.{\v\'0a}\tab}b", "1.\tb", vec![]),
            (r"{\listtext 1.{\deleted\par}\tab}b", "1.\tb", vec![accepted]),
            // It stays with an item that has other text, a cell, or a mark.
            (r"{\listtext 1.\tab}b{\deleted c\par}d", "1.\tbd", vec![accepted]),
            (r"{\listtext 1.}{\deleted b}\cell{\deleted\par}c", "1.\tc", vec![accepted]),
            (r"{\pntext 1.\tab}{\deleted b\line}\par c", "1.\t\nc", vec![accepted]),
            (r"{\listtext 1.\tab}{\footnote x{\deleted\par}y}{\deleted\par}a", "1.\ta\nxy", vec![accepted]),
            // The next item goes on in the line of one whose mark is deleted.
            (r"{\listtext 1.\tab}b{\deleted\par}{\listtext 2.\tab}c", "1.\tbc", vec![accepted]),
            // Also past a note, whose own marks don't change that.
            (r"{\listtext 1.\tab}b{\deleted\par}{\footnote x\par y}{\listtext 2.\tab}c", "1.\tbc\nx\ny", vec![accepted]),
            // The number starts its line, also when the file has it after other text.
            (r"b{\footnote x{\deleted\par}}{\listtext 2.\tab}c", "2.\tbc\nx", vec![accepted]),
            // The notes in it are not counted.
            (r"a{\deleted\chftn{\footnote\chftn  x}}b\chftn{\footnote\chftn  y}", "ab1\n1 y", vec![accepted, notes]),
            (
                r"a{\footnote x{\deleted y}z}{\header h{\deleted i}}",
                "a\nxz\nh",
                vec![accepted, "the RTF file's headers and footers were placed after its text, each one once"],
            ),
            (r"a{\revised{\footnote x}}", "a\nx", vec![accepted]),
            // Marks that no text of the document has.
            (r"a{\*\zz\deleted b}{\deleted\b}\deleted0\revised0", "a", vec![]),
        ] {
            assert_eq!(placed(body), (text.to_string(), warnings.iter().map(ToString::to_string).collect()), "{body}");
        }
    }

    #[test]
    fn a_list_number_that_is_left_out_leaves_the_paragraph_as_it_was() {
        use Justify::{Center, Right};
        for (body, justify) in [
            (r"\qr a\cell{\listtext\pard 1.}{\deleted b\par}", Right),
            // Formatting after the number is the paragraph's.
            (r"\qr a\cell{\listtext\pard 1.}\qc{\deleted b\par}", Center),
        ] {
            let s = read(&format!("{{\\rtf1{body}}}"));
            assert_eq!((text_of(&s).as_str(), s.paras.first().map(|p| p.justify)), ("a", Some(justify)), "{body}");
        }
    }

    #[test]
    fn cells_are_tabs_and_rows_paragraphs() {
        let s = read(r"{\rtf1\trowd\cellx100\cellx200 a\cell b\cell\row\trowd c\cell\cell d\cell\row}");
        assert_eq!(text_of(&s), "a\tb\nc\t\td");
    }

    #[test]
    fn paragraph_formatting_after_the_last_character_applies() {
        let s = read(r"{\rtf1 One\par Two\qc\li400}");
        let justify: Vec<Justify> = s.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justify, [Justify::Left, Justify::Center]);
        assert_eq!(s.paras.last().map(|p| p.left_indent), Some(20.0));
    }

    #[test]
    fn justified_right_to_left_paragraphs_end_their_last_line_on_the_right() {
        let s = read(concat!(
            r"{\rtf1\pard\rtlpar\qj a\par\pard\qj\rtlpar b\par\pard\qj c\par\pard\rtlpar\ltrpar\qj d\par",
            r"\pard\rtlpar\ql e\par\pard\rtlpar\qr f\par\pard\rtlpar\qc g\par\pard\rtlpar\qd h}"
        ));
        let justify: Vec<Justify> = s.paras.iter().map(|p| p.justify).collect();
        use Justify::*;
        assert_eq!(justify, [JustifyRight, JustifyRight, JustifyLeft, JustifyLeft, Left, Right, Center, JustifyAll]);
        assert_eq!(s.paras.first().and_then(|p| p.direction), Some(ParaDirection::RightToLeft));
    }

    #[test]
    fn deep_nesting_and_stray_braces_end_cleanly() {
        let deep = format!("{{\\rtf1 {}x{}}}", "{".repeat(5000), "}".repeat(5000));
        assert_eq!(crate::tests::with_stack(1 << 20, || text_of(&read(&deep))), "x");
        assert_eq!(text_of(&read(r"{\rtf1 unclosed {\b group")), "unclosed group");
        assert!(!is_complete(br"{\rtf1 unclosed {\b group"), "cut short");
        assert!(is_complete(br"{\rtf1 a \{ b \} c \\}"), "escaped braces");
        assert!(is_complete(b"{\\rtf1 done}\r\n{ trailing bytes"), "bytes after the document's group");
        assert!(is_complete(b"{\\rtf1 {\\*\\blipuid x}{\\pict\\bin3 {{{}}"), "binary data");
        assert!(!is_complete(b"{\\rtf1 {\\pict\\bin9 }}"), "binary data past the end of the file");
        assert!(!is_complete(b"{\\rtf1 {\\pict\\bin99999999999 }}"), "an overflowing binary length");
        assert!(import(b"{\\rt", "file.place").is_err(), "not RTF");
        assert!(import(b"Plain words", "file.place").is_err(), "not RTF");
    }

    #[test]
    fn too_many_paragraphs_or_runs_are_refused() {
        let most = format!("{{\\rtf1 {}}}", "a\\par ".repeat(MAX_PARAGRAPHS));
        assert_eq!(read(&most).paras.len(), MAX_PARAGRAPHS);
        let paras = format!("{{\\rtf1 {}a}}", "a\\par ".repeat(MAX_PARAGRAPHS));
        assert!(import(paras.as_bytes(), "file.place").is_err());
        let marks = format!("{{\\rtf1 {}}}", "a\\par ".repeat(MAX_PARAGRAPHS + 1));
        assert!(import(marks.as_bytes(), "file.place").is_err());
        let runs = format!("{{\\rtf1 {}}}", "{\\b a}b".repeat(MAX_RUNS / 2 + 1));
        assert!(import(runs.as_bytes(), "file.place").is_err());
    }

    #[test]
    fn notes_place_after_the_text_with_their_numbers_at_their_references() {
        let (s, warnings) = import(
            concat!(
                r"{\rtf1\ansi Mead{\super\chftn}{\footnote\pard\plain {\up6\chftn } See Sahlins.\par}, and Bateson{\super\chftn}",
                r"{\footnote\ftnalt\pard\plain\qc {\b\chftn} Geertz.}{\super\chftn}{\*\footnote\pard\plain{\chftn} Boas.}.\par\par}"
            )
            .as_bytes(),
            "file.place",
        )
        .unwrap();
        let raised = |r: &TextRun| matches!(r.style.position, CharPosition::Superscript(_));
        let runs: Vec<_> = s.runs.iter().map(|r| (r.text.as_str(), raised(r), r.style.baseline_shift, r.style.font_style.as_str())).collect();
        assert_eq!(
            runs,
            [
                ("Mead", false, 0.0, "Regular"),
                ("1", true, 0.0, "Regular"),
                (", and Bateson", false, 0.0, "Regular"),
                ("i2", true, 0.0, "Regular"),
                (".\n", false, 0.0, "Regular"),
                ("1", false, 3.0, "Regular"),
                (" See Sahlins.\n2 Boas.\n", false, 0.0, "Regular"),
                ("i", false, 0.0, "Bold"),
                (" Geertz.", false, 0.0, "Regular"),
            ]
        );
        let justify: Vec<Justify> = s.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justify, [Justify::Left, Justify::Left, Justify::Left, Justify::Center]);
        assert_eq!(warnings, Vec::<String>::new());
    }

    #[test]
    fn a_note_starts_in_the_default_formatting_and_the_text_goes_on_in_its_own() {
        let s = read(r"{\rtf1{\b\qr bold{\footnote plain\i\qc} more}}");
        let runs: Vec<_> = s.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
        assert_eq!(runs, [("bold more\n", "Bold"), ("plain", "Regular")]);
        let justify: Vec<Justify> = s.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justify, [Justify::Right, Justify::Center]);
    }

    #[test]
    fn escaped_line_feeds_end_paragraphs_in_the_text_and_in_notes() {
        let s = read(concat!(r"{\rtf1\qc Title\'0a{\footnote\qr x\'0a\ql y\'0a\u", "10", r"?}{\footnote\qc z}}"));
        assert_eq!(text_of(&s), "Title\nx\ny\nz");
        let justify: Vec<Justify> = s.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justify, [Justify::Center, Justify::Right, Justify::Left, Justify::Center]);
    }

    #[test]
    fn notes_keep_their_own_marks_and_count_the_automatic_ones() {
        for (body, text) in [
            (r"a{\super *}{\footnote{\super *} star}b{\chftn}{\footnote{\chftn} one}", "a*b1\n* star\n1 one"),
            // The number is only before the note, or only in it.
            (r"a\chftn{\footnote x}b", "a1b\nx"),
            (r"a{\footnote\chftn  x}b", "ab\n1 x"),
            // Text between the number and the note, and a number without a note.
            (r"a\chftn  {\footnote\chftn  x}b", "a1 b\n1 x"),
            (r"a\chftn b\par c{\footnote x}", "ab\nc\nx"),
            (r"a\chftn b\chftn{\footnote x}", "ab1\nx"),
            // A note stays a footnote once it has its number.
            (r"a\chftn{\footnote\chftn\ftnalt  x}", "a1\n1 x"),
            // A blank note places its number alone, and counts.
            (r"a\chftn{\footnote\pard\par  }b\chftn{\footnote x}", "a1b2\nx"),
            // Text that is blank gives way to the notes.
            (r"\pard {\footnote x}\par", "x"),
        ] {
            assert_eq!(placed(body), (text.to_string(), vec![]), "{body}");
        }
    }

    #[test]
    fn notes_in_tables_and_tables_in_notes_keep_their_cells() {
        for (body, text) in [
            (r"\trowd a\cell b\chftn{\footnote\trowd n\cell m\cell\row}\cell\row c", "a\tb1\nc\nn\tm"),
            (r"\trowd a\cell\chftn{\footnote x}\cell\row b", "a\t1\nb\nx"),
            (r"\trowd a\cell{\footnote x}b\cell\row c", "a\tb\nc\nx"),
            (r"a{\footnote\trowd n\cell}b", "ab\nn"),
        ] {
            assert_eq!(placed(body), (text.to_string(), vec![]), "{body}");
        }
    }

    #[test]
    fn notes_left_out_are_not_counted_and_only_ones_of_the_text_are_warned_about() {
        // Note separators, and notes in destinations that are not the text.
        let skipped = concat!(
            r"{\*\ftnsep\chftnsep sep}{\*\ftnsepc\chftnsepc sep}{\ftncn c}{\*\aftnsep\chftnsep sep}{\aftnsepc sep}{\aftncn c}",
            r"{\annotation h{\footnote\chftn}}{\field{\*\fldinst X{\footnote\chftn}}{\fldrslt r\chftn{\footnote\chftn  kept}}}",
            r"{\nonesttables q\chftn{\footnote\chftn}}"
        );
        assert_eq!(placed(skipped), ("r1\n1 kept".to_string(), vec![]));
        let hidden = r"a{\v h\chftn{\footnote\chftn  x}}b\chftn{\footnote\chftn  y}";
        assert_eq!(placed(hidden), ("ab1\n1 y".to_string(), vec!["the RTF file's notes in hidden or deleted text were left out".to_string()]));
        // The number before a note that is left out is not that of the next one.
        assert_eq!(placed(r"a\chftn{\*\zz{\footnote x}}b*{\footnote * y}"), ("ab*\n* y".to_string(), vec![]));
        let hidden = r"a\chftn{\v{\footnote x}}b*{\footnote * star}c\chftn{\footnote y}";
        assert_eq!(
            placed(hidden),
            ("ab*c1\n* star\ny".to_string(), vec!["the RTF file's notes in hidden or deleted text were left out".to_string()])
        );
        let nested = "the RTF file's notes in other notes or in groups nested more than 512 deep were left out";
        assert_eq!(placed(r"a{\footnote x{\footnote\chftn y}z}"), ("a\nxz".to_string(), vec![nested.to_string()]));
        let deep = format!("{}a{{\\footnote x}}{}b", "{".repeat(600), "}".repeat(600));
        assert_eq!(crate::tests::with_stack(1 << 20, || placed(&deep)), ("ab".to_string(), vec![nested.to_string()]));
    }

    #[test]
    fn destinations_past_the_deepest_group_read_end_with_their_group() {
        let wrapped = |n: usize, body: &str| {
            let deep = format!("{}{body}{}", "{".repeat(n), "}".repeat(n));
            crate::tests::with_stack(1 << 20, || placed(&deep))
        };
        for (body, text) in [
            (r"a{\*\zz x{\b y}}b", "ab"),
            (r"a{\*\zz{\pict 0}x}b", "ab"),
            (r"a{\info{\title T}}b", "ab"),
            (r"a{\fonttbl{\f0 Arial;}}b", "ab"),
            (r"a{\colortbl;\red255;}b", "ab"),
            (r"a{\field{\*\fldinst X}{\fldrslt r}}b", "arb"),
        ] {
            // The document's group is one more around the text.
            for n in MAX_GROUPS - 3..MAX_GROUPS + 2 {
                assert_eq!(wrapped(n, body), (text.to_string(), vec![]), "{body} in {n} groups");
            }
        }
        // A destination in a font table ends in the table, a group in a name does not end the name,
        // and a name needs no semicolon before the next font or the end of the table.
        for (fonts, names) in [
            (r"{\fonttbl{\f0{\*\panose 0}One;}{\f1 Two}}\f0 a\f1 b", ["One", "Two"]),
            (r"{\fonttbl{\f0 Times {New} Roman;}{\f1 One {Two}}}\f0 a\f1 b", ["Times New Roman", "One Two"]),
            (r"{\fonttbl{\f0 One{\*\falt Two} Three}{\f1 Four}}\f0 a\f1 b", ["One Three", "Four"]),
            (r"{\fonttbl{\f0{\panose 0}One{\falt Two};}{\f1{\fontemb{\fontfile x}0}Three}}\f0 a\f1 b", ["One", "Three"]),
        ] {
            for n in (0..2).chain(MAX_GROUPS - 4..MAX_GROUPS + 2) {
                let deep = format!("{{\\rtf1 {}{fonts}{}}}", "{".repeat(n), "}".repeat(n));
                let story = crate::tests::with_stack(1 << 20, || read(&deep));
                let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str())).collect();
                assert_eq!(runs, [("a", names[0]), ("b", names[1])], "{fonts} in {n} groups");
            }
        }
        let left_out = vec!["the RTF file's notes in other notes or in groups nested more than 512 deep were left out".to_string()];
        // The outer note is the deepest group read, and the one in it is past the limit.
        let n = MAX_GROUPS - 2;
        assert_eq!(wrapped(n, r"a{\footnote x{\footnote omitted}y}b"), ("ab\nxy".to_string(), left_out.clone()));
        assert_eq!(wrapped(n, r"a{\footnote x{\*\zz s}y}b"), ("ab\nxy".to_string(), vec![]));
        assert_eq!(wrapped(n + 1, r"a{\footnote omitted}b"), ("ab".to_string(), left_out));
    }

    #[test]
    fn a_files_own_numbering_of_its_notes_is_warned_about() {
        let footnotes = "the RTF file's own numbering of its footnotes was left out: they are numbered from 1";
        let endnotes = "the RTF file's own numbering of its endnotes was left out: they are numbered from i";
        for (words, warnings) in [
            // The numbering VectorCraft gives, and words about notes that are not about numbers.
            (r"\ftnstart1\ftnrstcont\ftnnar\aftnstart1\aftnrstcont\aftnnrlc\sftnnar\saftnnrlc\ftnbj\sftntj", vec![]),
            (r"\ftnstart5", vec![footnotes]),
            (r"\ftnrestart", vec![footnotes]),
            (r"\sftnrstpg", vec![footnotes]),
            (r"\sftnnalc", vec![footnotes]),
            (r"\aftnstart2", vec![endnotes]),
            (r"\saftnrestart", vec![endnotes]),
            (r"\ftnnrlc\aftnnar", vec![footnotes, endnotes]),
        ] {
            let body = format!("{words} a\\chftn{{\\footnote x}}\\chftn{{\\footnote\\ftnalt y}}");
            assert_eq!(placed(&body), ("a1i\nx\ny".to_string(), warnings.iter().map(ToString::to_string).collect()), "{words}");
        }
        assert_eq!(placed(r"\ftnnalc\aftnnar a*{\footnote * x}"), ("a*\n* x".to_string(), vec![]), "no automatic numbers");
    }

    #[test]
    fn a_note_cut_short_places_and_nested_groups_do_not_end_one() {
        assert_eq!(text_of(&read(r"{\rtf1 a\chftn{\footnote{\chftn} cut")), "a1\n1 cut");
        assert_eq!(text_of(&read(r"{\rtf1 a{\footnote x{\b y")), "a\nxy");
        let deep = format!("a{{\\footnote {}x{}y}}b", "{".repeat(5000), "}".repeat(5000));
        assert_eq!(crate::tests::with_stack(1 << 20, || placed(&deep)), ("ab\nxy".to_string(), vec![]));
    }

    #[test]
    fn notes_read_unicode_and_code_page_text() {
        // `\u` then 26085: the first character of "日本".
        let body = concat!(r"\uc2 a{\footnote\u", "26085", r"??\uc1\u-10179?\u-8704? caf\'e9 }b\u233??c");
        assert_eq!(placed(body), ("abéc\n日😀 café ".to_string(), vec![]));
        assert_eq!(text_of(&read(r"{\rtf1\mac a{\footnote\'8e}}")), "a\né", "Mac Roman");
        let upr = r"a\chftn{\upr{\footnote\chftn  caf?}{\*\ud{\footnote\chftn  caf\u233?}}}b";
        assert_eq!(placed(upr), ("a1b\n1 café".to_string(), vec![]), "the Unicode one of a `\\upr` group's notes");
        // The number before a note that the Unicode group leaves out is not that of the next note.
        let upr = r"a\chftn{\upr{{\footnote x}}{\*\ud{\*\zz{\footnote x}}}}b*{\footnote * y}c\chftn{\footnote z}";
        assert_eq!(placed(upr).0, "ab*c1\n* y\nz");
    }

    #[test]
    fn notes_read_in_the_code_page_of_the_document_or_their_font() {
        for (body, text) in [
            (r"\ansicpg1251 \'c8{\footnote\'ec\'ff}\'c8", "ИИ\nмя"),
            (r"\ansicpg932 \'93\'fa\chftn{\footnote\chftn\'96\'7b}", "日1\n1本"),
            (r"\deff0{\fonttbl{\f0\fcharset204 C;}{\f1\fcharset161 G;}}\'c8{\footnote{\f1\'c1}\'c8}\'c8", "ИИ\n\u{391}И"),
            // A lead byte that a note, its automatic number or its end cuts off stays where it is.
            (r"\ansicpg932 a\'93{\footnote\'96\'7b}b", "a\u{FFFD}b\n本"),
            (r"\ansicpg932 a{\'93\footnote x}b", "a\u{FFFD}b\nx"),
            (r"\ansicpg932 a\'93\chftn{\footnote x}", "a\u{FFFD}1\nx"),
            (r"\ansicpg932 a{\footnote\'93\chftn}b", "ab\n\u{FFFD}1"),
            (r"\ansicpg932 a{\footnote x\'96}\'7b", "a{\nx\u{FFFD}"),
        ] {
            assert_eq!(placed(body), (text.to_string(), vec![]), "{body}");
        }
        assert_eq!(text_of(&read(r"{\rtf1\ansicpg932 a{\footnote x\'93")), "a\nx\u{FFFD}", "a file cut short in a note");
    }

    #[test]
    fn notes_count_toward_the_limits_of_the_text() {
        let import =
            |body: String| import(format!("{{\\rtf1 {body}}}").as_bytes(), "file.place").map(|(s, _)| s.paras.len()).map_err(|e| e.to_string());
        let refused = |body: String| import(body).unwrap_err();
        // The paragraphs of the text and one in a note.
        let paragraphs = |n: usize| format!("{}a{{\\footnote x}}", "a\\par ".repeat(n));
        assert_eq!(import(paragraphs(MAX_PARAGRAPHS - 2)), Ok(MAX_PARAGRAPHS));
        assert!(refused(paragraphs(MAX_PARAGRAPHS - 1)).contains("at most 100000 paragraphs"));
        // Paragraphs in a note.
        let long = |n: usize| format!("a{{\\footnote {}x}}", "x\\par ".repeat(n));
        assert_eq!(import(long(MAX_PARAGRAPHS - 2)), Ok(MAX_PARAGRAPHS));
        assert!(refused(long(MAX_PARAGRAPHS - 1)).contains("at most 100000 paragraphs"));
        // Notes, each of them a paragraph and a run.
        let notes = |n: usize| format!("a{}", "{\\footnote x}".repeat(n));
        assert_eq!(import(notes(MAX_RUNS - 1)), Ok(MAX_RUNS));
        assert!(refused(notes(MAX_RUNS)).contains("100000 runs"));
        // Runs in a note.
        assert!(refused(format!("a{{\\footnote {}}}", "{\\b a}b".repeat(MAX_RUNS / 2))).contains("100000 runs"));
        // Endnote 3888 is numbered with 15 letters, however often it writes its number.
        let numbers = |n: usize| format!("a{}{{\\footnote\\ftnalt {}}}", "{\\footnote\\ftnalt\\chftn}".repeat(3887), "\\chftn".repeat(n));
        assert_eq!(import(numbers(1)), Ok(3889));
        assert!(refused(numbers(text::MAX_TEXT / 15)).contains("too many note numbers"));
    }
}
