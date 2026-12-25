//! Placing an RTF file: its text set as area type with the character and paragraph formatting
//! VectorCraft has, read as the Rich Text Format (RTF) Specification 1.9.1 describes the format
//! (<https://www.microsoft.com/en-us/download/details.aspx?id=10725>).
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
//!
//! Other control words are skipped, and so are hidden text (`\v`) and the groups of destinations
//! that are not the document's text: every other `\*` destination, the style sheet, document
//! information, pictures, objects, shapes, headers, footers, notes, note separators, the text for
//! readers without nested tables (`\nonesttables`) and field instructions (a field's result is
//! read).
//! Groups nested deeper than [`MAX_GROUPS`] share the formatting of the deepest one read, and a
//! file with more than [`MAX_PARAGRAPHS`] paragraphs or [`MAX_RUNS`] runs of one formatting is
//! refused.

use std::collections::HashMap;

use craft_codepage::{MAC_ROMAN_CODE_PAGE, SYMBOL_CODE_PAGE, charset_code_page, is_text_code_page};
use craft_rtf::TextDecoder;
use vectorcraft_doc::text::ParaList;
use vectorcraft_doc::{CharPosition, CharStyle, Justify, ParaDirection, ParaStyle, ScriptMetrics, TextRun};

use super::docx::{marker_stop, settle};
use super::text::{self, Story};
use super::{Paint, Result, bad, fileio};

mod lists;
mod merged;

/// RTF files as `file.place` reports them (not a format `document.open` reads).
pub(super) const FORMAT: fileio::Format = fileio::Format {
    id: "rtf",
    label: "RTF",
    extensions: fileio::RTF_EXTS,
    mime: "application/rtf",
    read: true,
    write: false,
    raster: false,
    options: &[],
};

/// The deepest group nesting read; deeper groups share the formatting of the deepest one read.
const MAX_GROUPS: usize = 512;
/// The most fonts and colors the font and color tables hold.
const MAX_TABLE: usize = 4096;
/// The reader adds no more characters to a font name once it holds this many bytes.
const MAX_NAME: usize = 256;
/// The most paragraphs placed type takes from one RTF file.
const MAX_PARAGRAPHS: usize = 100_000;
/// The most runs of one character formatting placed type takes from one RTF file.
const MAX_RUNS: usize = 100_000;

/// Does `bytes` hold an RTF file (`{\rtf` after any white space)?
pub(super) fn is_rtf(bytes: &[u8]) -> bool {
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(bytes.len());
    bytes.get(start..).is_some_and(|b| b.starts_with(b"{\\rtf"))
}

/// Does the RTF file `bytes` close every group it opens? A control symbol's escaped brace (`\{`,
/// `\}`), an escaped backslash (`\\`) and the bytes of `\binN` binary data open and close nothing.
/// A file that ends inside a group was cut short; bytes after the outermost group's closing brace
/// are not checked.
pub(super) fn is_complete(bytes: &[u8]) -> bool {
    let mut depth = 0usize;
    let mut i = 0;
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
                    _ => return false,
                }
                continue;
            }
            b'{' => depth += 1,
            // The document ends where its outermost group closes; bytes after it are not read.
            b'}' if depth <= 1 => return true,
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    false
}

/// The text of an RTF file's `bytes` with its character and paragraph formatting and its lists, and
/// warnings about what changed.
pub(super) fn import(bytes: &[u8], cmd: &str) -> Result<(Story, Vec<String>)> {
    if bytes.len() > text::MAX_TEXT {
        return Err(bad(cmd, format!("the RTF file is too large to place as type (at most {} MB)", text::MAX_TEXT >> 20)));
    }
    if !is_rtf(bytes) {
        return Err(bad(cmd, "not an RTF file: it doesn't start with {\\rtf"));
    }
    let mut r = Reader::default();
    // The words that say which cells are covered can come after the cells.
    if merged::has_covered_cells(bytes) {
        let mut first = Reader { cells: merged::Cells::first_reading(), ..Reader::default() };
        read_file(bytes, &mut first);
        r.cells = first.cells.second_reading();
    }
    read_file(bytes, &mut r);
    r.finish(cmd)
}

/// Reads the RTF file `bytes` with `r`, up to the end of its outermost group.
fn read_file(bytes: &[u8], r: &mut Reader) {
    let mut i = bytes.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
    let mut starred = false;
    while let Some(&b) = bytes.get(i) {
        if r.full {
            break;
        }
        i += 1;
        match b {
            b'{' => {
                starred = false;
                r.open();
            }
            b'}' => {
                starred = false;
                // The end of the outermost group is the end of the document.
                if !r.close() {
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
                        r.skip = r.skip.saturating_sub(1);
                        continue;
                    }
                    r.word(word, n, std::mem::take(&mut starred));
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
                            r.byte(v);
                        }
                    }
                    b'\r' | b'\n' => r.word("par", None, false),
                    b'\t' => r.put('\t'),
                    b'~' => r.put('\u{A0}'),
                    b'-' => r.put('\u{AD}'),
                    b'_' => r.put('\u{2011}'),
                    // These bytes can be the trail byte of a double-byte character.
                    b'\\' | b'{' | b'}' => r.byte(next),
                    // Other control symbols (index entries, formula characters) count as one
                    // character of a `\uN` fallback.
                    _ => r.skip = r.skip.saturating_sub(1),
                }
            }
            // Line breaks in the file are not text.
            b'\r' | b'\n' => {}
            b'\t' => r.put('\t'),
            0..=0x1F => {}
            _ => r.byte(b),
        }
    }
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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Script {
    #[default]
    Normal,
    Super,
    Sub,
}

/// Character formatting (what `\plain` resets).
#[derive(Clone, Copy, Debug, PartialEq)]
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
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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

/// The state a group keeps: it is restored when the group ends.
#[derive(Clone, Copy, Debug)]
struct Group {
    dest: Dest,
    chars: Chars,
    para: Para,
    /// How many fallback characters follow each `\uN`.
    uc: usize,
    /// A `\upr` group: of its two groups, the ANSI one is skipped and the `\*\ud` one is read.
    upr: bool,
    /// How many table cells and rows had ended ([`merged::Cells::ended`]) at the last `\pard`.
    pard: Option<usize>,
    /// The same at the last `\plain`.
    plain: Option<usize>,
}

impl Default for Group {
    fn default() -> Self {
        Self { dest: Dest::Body, chars: Chars::default(), para: Para::default(), uc: 1, upr: false, pard: None, plain: None }
    }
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
    default_font: i32,
    fonts: HashMap<i32, String>,
    font_sets: HashMap<i32, FontSet>,
    /// The font the font table is naming.
    font: i32,
    font_name: String,
    colors: Vec<Option<[u8; 3]>>,
    rgb: [Option<u8>; 3],
    /// Fallback characters of a `\uN` still to skip.
    skip: usize,
    /// The high surrogate of a character written as two `\uN`.
    high: Option<u16>,
    /// A cell just ended: a tab goes before the next character of its row.
    cell_tab: bool,
    /// The cell being read has placed text or an end of a paragraph.
    cell_text: bool,
    /// The formatting at the end of the last cell that isn't covered, for the tab to a blank one. A cell
    /// that is all hidden doesn't count, and neither do hidden characters.
    cell_end: (Para, Chars),
    /// How deep in tables the last cell is whose mark is hidden, until a mark in its row that isn't.
    hidden_end: Option<usize>,
    /// The formatting at the end of the last cell when that one is covered, as visible text has it.
    covered_end: Option<(Para, Chars)>,
    /// The covered cells of the file's tables.
    cells: merged::Cells,
    /// The text, in runs of one character formatting; paragraphs end with `\n`.
    spans: Vec<(String, Chars)>,
    /// The formatting of each paragraph that has ended.
    paras: Vec<Para>,
    /// The formatting of the paragraph being read, as at its last character or paragraph
    /// formatting word.
    last: Para,
    lists: lists::FileLists,
    line: lists::Line,
    /// Past [`MAX_PARAGRAPHS`], [`MAX_RUNS`] or the most text of list markers.
    full: bool,
}

impl Reader {
    fn open(&mut self) {
        self.finish_bytes();
        self.skip = 0;
        if self.stack.len() >= MAX_GROUPS {
            self.overflow += 1;
        } else {
            self.stack.push(self.group);
            if std::mem::take(&mut self.group.upr) {
                self.group.dest = Dest::Skip;
            }
        }
    }

    /// Ends a group; false when it was the outermost one.
    fn close(&mut self) -> bool {
        self.finish_bytes();
        self.skip = 0;
        if self.overflow > 0 {
            self.overflow -= 1;
            return true;
        }
        if self.group.dest == Dest::Fonts {
            self.commit_font();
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

    fn commit_font(&mut self) {
        let name = std::mem::take(&mut self.font_name);
        let name = name.trim();
        if !name.is_empty() && self.fonts.len() < MAX_TABLE {
            self.lists.name_font(self.font, name);
            self.fonts.insert(self.font, name.to_string());
        }
    }

    fn commit_color(&mut self) {
        let rgb = std::mem::take(&mut self.rgb);
        if self.colors.len() < MAX_TABLE {
            self.colors.push(rgb.iter().any(Option::is_some).then(|| rgb.map(|v| v.unwrap_or(0))));
        }
    }

    /// The character set of the font the font table is naming; None once the table is full.
    fn font_set(&mut self) -> Option<&mut FontSet> {
        if self.font_sets.len() >= MAX_TABLE && !self.font_sets.contains_key(&self.font) {
            return None;
        }
        Some(self.font_sets.entry(self.font).or_default())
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
        let document = self.ansicpg.or(self.charset).unwrap_or(1252);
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
        if page != self.byte_page {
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
    }

    /// Adds the characters `read` takes from the decoder to the current destination. When a byte
    /// is not the trail byte of the lead byte before it, U+FFFD comes before the byte's own
    /// character, in the lead byte's formatting `lead`.
    fn decode(&mut self, lead: Chars, read: impl FnOnce(&mut TextDecoder, &mut String)) {
        let mut decoded = std::mem::take(&mut self.decoded);
        read(&mut self.decoder, &mut decoded);
        let mut own = decoded.as_str();
        if let Some(rest) = own.strip_prefix(char::REPLACEMENT_CHARACTER).filter(|rest| !rest.is_empty()) {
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
        match self.group.dest {
            // A line end's code (`\'0a`) isn't a paragraph's end.
            Dest::Body if self.group.chars.hidden || matches!(c, '\n' | '\r') || self.left_out() => {}
            Dest::Body => {
                if std::mem::take(&mut self.cell_tab) {
                    self.push('\t');
                }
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

    /// Adds `c` to the document's text in the current character formatting.
    fn push(&mut self, c: char) {
        let chars = self.group.chars;
        let runs = self.spans.len();
        match self.spans.last_mut() {
            Some((s, f)) if *f == chars => s.push(c),
            _ if runs >= MAX_RUNS => {
                self.full = true;
                return;
            }
            _ => self.spans.push((c.to_string(), chars)),
        }
        self.last = self.group.para;
        // The end of a paragraph before the table isn't in a cell.
        self.cell_text = c != '\n' || self.last.table;
    }

    /// Ends the paragraph being read at control word `w` (unless its mark is hidden text).
    fn end_paragraph(&mut self, w: &str) {
        self.finish_bytes();
        if self.group.dest != Dest::Body {
            return;
        }
        if matches!(w, "par" | "sect") {
            self.end_tables();
        }
        if self.left_out() {
            if w == "sect" {
                self.lists.end_section();
            }
            return;
        }
        if self.group.chars.hidden {
            if matches!(w, "par" | "sect") {
                self.join_line();
            }
            if w == "sect" {
                self.lists.end_section();
            }
            return;
        }
        if self.paras.len() >= MAX_PARAGRAPHS {
            self.full = true;
            return;
        }
        let para = self.end_line(w);
        if w == "sect" {
            self.lists.end_section();
        }
        self.cell_tab = false;
        self.paras.push(para);
        self.push('\n');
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

    /// The rest of the current group is part of `dest`; the bytes before it are not.
    fn begin(&mut self, dest: Dest) {
        self.finish_bytes();
        self.group.dest = dest;
    }

    /// The text after this point is hidden (`\v`) or not. A lead byte waiting for its trail byte
    /// ends with the text before a change, so no character is part hidden and part visible.
    fn set_hidden(&mut self, hidden: bool) {
        if self.group.chars.hidden != hidden {
            self.finish_bytes();
            self.group.chars.hidden = hidden;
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
            return;
        }
        if self.list_word(w, n, starred) || self.table_word(w, n, starred) {
            return;
        }
        // An ignorable destination (`\*`): VectorCraft reads none of the others.
        if starred {
            self.begin(Dest::Skip);
            return;
        }
        if self.group.dest == Dest::Skip {
            return;
        }
        // `\b`, `\b1`: on; `\b0`: off.
        let on = n != Some(0);
        let v = n.unwrap_or(0);
        let para = self.group.para;
        let c = &mut self.group.chars;
        let p = &mut self.group.para;
        match w {
            "fonttbl" => self.begin(Dest::Fonts),
            "colortbl" => self.begin(Dest::Colors),
            "upr" => self.group.upr = true,
            "stylesheet" | "info" | "pict" | "object" | "shp" | "nonshppict" | "header" | "headerl" | "headerr" | "headerf" | "footer"
            | "footerl" | "footerr" | "footerf" | "footnote" | "annotation" | "fldinst" | "pn" | "listtable" | "listoverridetable" | "revtbl"
            | "rsidtbl" | "filetbl" | "bkmkstart" | "bkmkend" | "xe" | "tc" | "txe" | "template" | "ftnsep" | "ftnsepc" | "ftncn" | "aftnsep"
            | "aftnsepc" | "aftncn" | "nonesttables" => self.begin(Dest::Skip),
            "ansi" => self.charset = Some(1252),
            "mac" => self.charset = Some(MAC_ROMAN_CODE_PAGE),
            "pc" => self.charset = Some(437),
            "pca" => self.charset = Some(850),
            "ansicpg" => self.ansicpg = readable_page(v).or(self.ansicpg),
            "deff" => self.default_font = v,
            "f" if self.group.dest == Dest::Fonts => {
                self.finish_bytes();
                self.commit_font();
                self.font = v;
                self.font_sets.remove(&v);
            }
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
            "par" | "line" | "sect" => self.end_paragraph(w),
            "row" if self.group.dest == Dest::Body => self.end_table_row(w),
            "nestrow" if matches!(self.group.dest, Dest::Body | Dest::NestedRow) => self.end_table_row(w),
            "cell" | "nestcell" if self.group.dest == Dest::Body => self.end_table_cell(w == "nestcell"),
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
                self.set_hidden(false);
                self.group.chars = Chars::default();
                self.group.plain = Some(self.cells.ended);
            }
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
            "v" => self.set_hidden(on),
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
            _ => {}
        }
        // Paragraph formatting after a paragraph's last character still applies to it.
        if self.group.para != para && self.group.dest == Dest::Body && !self.left_out() {
            self.last = self.group.para;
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

    /// The text read, without blank paragraphs at its end, and each paragraph's attributes, with
    /// warnings about what changed.
    fn finish(mut self, cmd: &str) -> Result<(Story, Vec<String>)> {
        let too_many = || {
            bad(
                cmd,
                format!(
                    "the RTF file has too many paragraphs or formatting changes to place as type (at most {MAX_PARAGRAPHS} paragraphs and {MAX_RUNS} runs)"
                ),
            )
        };
        self.finish_bytes();
        let last = if self.full { self.last } else { self.end_text() };
        if self.lists.too_long {
            let most = text::MAX_TEXT >> 20;
            return Err(bad(cmd, format!("the RTF file's list numbers and bullets are too much text to place as type (at most {most} MB)")));
        }
        if self.full {
            return Err(too_many());
        }
        self.paras.push(last);
        let mut all: String = self.spans.iter().map(|(s, _)| s.as_str()).collect();
        while self.paras.len() > 1
            && let Some(at) = all.rfind('\n')
            && all.get(at + 1..).is_some_and(|tail| tail.trim().is_empty())
        {
            all.truncate(at);
            self.paras.pop();
        }
        if self.paras.len() > MAX_PARAGRAPHS {
            return Err(too_many());
        }
        let right = settle(&all, &self.spans, self.paras.iter_mut().map(|p| (&mut p.list, p.marker_tab, p.right_marker)));
        let right_markers = right.into_iter().map(|(i, text, chars)| (i, TextRun::new(text, self.style(&chars)))).collect();
        let mut keep = all.len();
        let mut runs: Vec<TextRun> = vec![];
        for (s, chars) in &self.spans {
            let piece = s.get(..keep.min(s.len())).unwrap_or_default();
            keep -= piece.len();
            if piece.is_empty() {
                continue;
            }
            let style = self.style(chars);
            match runs.last_mut() {
                Some(r) if r.style == style => r.text.push_str(piece),
                _ => runs.push(TextRun::new(piece, style)),
            }
        }
        let points = |v: f64| (v / 20.0).clamp(-1296.0, 1296.0);
        let paras = self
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
        let warnings = self.lists.warnings();
        Ok((Story { runs, paras, right_markers, pictures: Default::default() }, warnings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rtf: &str) -> Story {
        import(rtf.as_bytes(), "file.place").unwrap().0
    }

    fn text_of(s: &Story) -> String {
        s.runs.iter().map(|r| r.text.as_str()).collect()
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
        ] {
            assert_eq!(text_of(&read(&format!(r"{{\rtf1\ansi\ansicpg932 {body}}}"))), text, "{body}");
        }
        assert_eq!(text_of(&read(r"{\rtf1\ansicpg932 A\'93")), "A\u{FFFD}", "the end of the file");
        // Bytes written as they are, without escapes.
        let (raw, _) = import(b"{\\rtf1\\ansicpg932 \x93\xFA\x96\\'7b}", "file.place").unwrap();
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
        let s = read(r"{\rtf1\ansi\ansicpg932 \'93\b\par A}");
        let read: Vec<_> = s.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
        assert_eq!(read, [("\u{FFFD}", "Regular"), ("\nA", "Bold")]);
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
            r"{\header H}A{\*\bkmkstart b}{\field{\*\fldinst HYPERLINK x}{\fldrslt link}}{\pict\pngblip 89504e47}\bin2 {}B}",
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
        assert_eq!(vectorcraft_testkit::with_stack(1 << 20, || text_of(&read(&deep))), "x");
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
}
