//! The lists of a Word 97-2003 document: the number or bullet each paragraph of a list is placed with, and
//! the indents of its level.
//!
//! - A paragraph's `sprmPIlfo` names a list format override (LFO) of the PlfLfo, which names a list (LSTF) of
//!   the PlfLst, and its `sprmPIlvl` the level (\[MS-DOC\] §2.4.6.3,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/1a0bc623-211f-44f6-828b-51993f16e586>).
//!   The level's formatting (LVL) is the override's own, else the list's, which follow the PlfLst.
//! - Numbers are counted as §2.4.6.4 says
//!   (<https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/361e48e1-ae56-4b62-a950-01664b2cc006>):
//!   the overrides of one list count on from each other, one with a start of its own takes it at its first
//!   paragraph, and each note, text box, header and footer counts by itself.
//! - The indents of the level replace the paragraph's, unless its `sprmPIlfo` is negative (§2.6.2,
//!   <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/484822ee-a9d9-4af4-8423-29fda67a6a58>).
//!   In a table they aren't applied, since a row is one paragraph. A paragraph is in a table when its
//!   properties say so or when the mark that ends its line ends a cell ([`Reader::line_in_cell`]).
//!
//! The markers are counted, written and placed as those of a `.docx` document are ([`Lists`]), and the same
//! limits hold. These rules are VectorCraft's own: a level's picture bullet is placed as the character the
//! level has for it, with a warning; a symbol font's bullet keeps its code at U+F000 to U+F0FF; the style that
//! a list links to a level is applied only where the paragraph names it; and a paragraph whose list or level
//! can't be read has no marker, with a warning.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use vectorcraft_doc::text::LIST_LEVELS;

use super::super::docx::{Format, Legal, Level, Lists, MAX_MARKER, Marker, RunProps, symbol_font};
use super::{
    Align, Char, Chars, CharsChange, Direct, Fib, Font, Formats, MAX_FIELDS, Para, Reader, Result, Sheet, Toggle, bytes_at, each_prl, numbers,
    u16_at, u32_at,
};

/// The FibRgFcLcb97 pairs of the PlfLst and the PlfLfo.
const PLF_LST: usize = 73;
const PLF_LFO: usize = 74;
/// The bytes of an LSTF, an LVLF and an LFO.
const LSTF: usize = 28;
const LVLF: usize = 28;
const LFO: usize = 16;
/// The most LFOs a paragraph can name.
const MAX_LFOS: usize = 0x07FE;
/// The `sprmPIlfo` of a paragraph in no list, which may be negative.
const NO_LFO: u16 = 0x07FF;
/// The `sprmPIlvl` of a paragraph that its list skips.
const SKIPPED: u8 = 0x0C;

/// The places in [`Items::levels`] of a list's levels.
type Levels = [Option<usize>; LIST_LEVELS];

/// A list that paragraphs name.
#[derive(Clone, Copy)]
struct Instance {
    /// Its place in [`Items::lists`].
    num: usize,
    levels: Levels,
}

/// The formatting of a list level that [`Level`] doesn't hold.
struct Formatting {
    /// The paragraph properties.
    papx: Vec<u8>,
    /// What the character properties do to the marker.
    chars: CharsChange,
    /// Its bullet is a picture.
    picture: bool,
}

/// A paragraph's place in a list.
#[derive(Clone, Copy)]
struct Place {
    /// None: the document has no such list that can be read.
    instance: Option<Instance>,
    level: usize,
}

/// The lists of the document, and what the reader keeps to place the marker of the paragraph being read.
#[derive(Default)]
pub(super) struct Items {
    lists: Lists,
    /// The names of the fonts of the font table.
    fonts: Vec<String>,
    /// The list of each LFO; None: it can't be read.
    instances: Vec<Option<Instance>>,
    levels: Vec<Formatting>,
    /// The paragraph's place in its list, until its marker is placed.
    numbered: Option<Place>,
    /// The formatting of the paragraph's mark, and of its text before any formatting of its own.
    mark: Chars,
    base: Chars,
    /// The paragraph's marker has been placed.
    marked: bool,
    /// The mark of the paragraph before was left out, so that its line goes on.
    joined: bool,
    /// Where the last line that [`Reader::line_in_cell`] looked at ends in the text, and whether it ends a
    /// table's cell.
    line: (usize, bool),
    /// A paragraph was placed whose list or level can't be read.
    unread: bool,
    /// A picture bullet was placed as its character.
    picture_bullets: bool,
}

/// A list level (LVL, §2.9.149).
struct Lvl<'a> {
    lvlf: &'a [u8],
    papx: &'a [u8],
    chpx: &'a [u8],
    /// The number text, in UTF-16.
    text: &'a [u8],
}

impl<'a> Lvl<'a> {
    /// The level at `at` of `bytes`, and moves `at` past it; None when it is cut short.
    fn read(bytes: &'a [u8], at: &mut usize) -> Option<Self> {
        let lvlf = bytes_at(bytes, *at, LVLF)?;
        let (chpx, papx) = (usize::from(*lvlf.get(24)?), usize::from(*lvlf.get(25)?));
        let papx_at = *at + LVLF;
        let text_at = papx_at + papx + chpx;
        let length = 2 * usize::from(u16_at(bytes, text_at)?);
        let lvl = Self {
            lvlf,
            papx: bytes_at(bytes, papx_at, papx)?,
            chpx: bytes_at(bytes, papx_at + papx, chpx)?,
            text: bytes_at(bytes, text_at + 2, length)?,
        };
        *at = text_at + 2 + length;
        Some(lvl)
    }

    /// Byte `at` of the LVLF.
    fn byte(&self, at: usize) -> u8 {
        self.lvlf.get(at).copied().unwrap_or_default()
    }

    /// The number the level starts at.
    fn start(&self) -> u32 {
        start_at(self.lvlf, 0)
    }

    /// The level, level `index` of its list, whose character properties do `chars`.
    fn level(&self, index: usize, chars: &CharsChange) -> Level {
        let format = match self.byte(4) {
            0x17 => Format::Bullet,
            0xFF => Format::None,
            nfc => numbers::style(nfc.into()).map_or(Format::Other, Format::Number),
        };
        let mut run = RunProps::default();
        (run.font, run.hidden) = (chars.font.map(usize::from), (chars.hidden == Toggle::Set(true)).then_some(true));
        let flags = self.byte(5);
        Level {
            index,
            start: self.start(),
            format,
            text: self.marker_text(format == Format::Bullet),
            suffix: match self.byte(15) {
                1 => " ",
                2 => "",
                _ => "\t",
            },
            right: flags & 3 == 2,
            legal: if flags & 4 != 0 { Legal::AllButTwoDigits } else { Legal::No },
            restart: (flags & 8 != 0).then_some(usize::from(self.byte(26))),
            run,
            ..Level::default()
        }
    }

    /// The number text as [`Level::text`] has it, without control characters and cut to [`MAX_MARKER`]
    /// bytes. `rgbxchNums` gives the places, from 1, of the characters that stand for the numbers of levels;
    /// a `bullet` has none.
    fn marker_text(&self, bullet: bool) -> String {
        let numbers = self.lvlf.get(6..15).filter(|_| !bullet).unwrap_or_default();
        let units = self.text.as_chunks::<2>().0.iter().map(|&u| u16::from_le_bytes(u));
        let (mut out, mut at) = (String::new(), 1);
        for c in char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)) {
            let place = at;
            at += c.len_utf16();
            let is_number = numbers.iter().take_while(|n| **n != 0).any(|n| usize::from(*n) == place);
            let piece = match c {
                '\0'..='\u{8}' if is_number => format!("%{}", u32::from(c) + 1),
                _ if is_number || c.is_control() => continue,
                '%' if !bullet => '\0'.into(),
                _ => c.into(),
            };
            if out.len() + piece.len() > MAX_MARKER {
                break;
            }
            out.push_str(&piece);
        }
        out
    }
}

/// The starting number at `at` of `bytes`; one that is out of range is 1.
fn start_at(bytes: &[u8], at: usize) -> u32 {
    u32_at(bytes, at).filter(|n| *n <= 0x7FFF).unwrap_or(1)
}

/// The PlfLst of the document whose tables are in the stream `table`, with the levels of its lists. They
/// follow it, its size doesn't count them, and they end before the PlfLfo when that is after them. None: it
/// is missing, or its size is too small for its lists or past the end of the stream.
fn plf_lst<'a>(table: &'a [u8], fib: &Fib) -> Option<&'a [u8]> {
    let &(start, size) = fib.fc_lcb.get(PLF_LST)?;
    let after = start.checked_add(size).filter(|&after| after as usize <= table.len())?;
    let next = fib.fc_lcb.get(PLF_LFO).filter(|(fc, _)| *fc >= after).map(|(fc, _)| *fc as usize);
    let lists = table.get(start as usize..next.unwrap_or(table.len()))?;
    let count = u16_at(lists, 0).map(usize::from)?;
    (size as usize >= 2 + LSTF * count).then_some(lists)
}

/// Is the bullet of a level with the character properties `chpx` a picture (`sprmCPbiGrf`)?
fn has_picture(chpx: &[u8]) -> bool {
    let mut picture = false;
    each_prl(chpx, |sprm, op| {
        if sprm == 0x4888 {
            picture = op.first().is_some_and(|b| b & 1 != 0);
        }
    });
    picture
}

impl Items {
    /// The lists of the document whose tables are in the stream `table`. Its paragraphs name the ones that
    /// can't be read too.
    pub(super) fn read(table: &[u8], fib: &Fib, sheet: &Sheet, fonts: &[Font], cmd: &str) -> Self {
        let mut items = Self::default();
        // Without overrides that can be read, every paragraph in a list names one that can't be.
        if let Ok(Some(overrides)) = fib.part(table, PLF_LFO, cmd) {
            items.fonts = fonts.iter().map(|f| f.name.clone()).collect();
            items.overrides(overrides, plf_lst(table, fib).unwrap_or_default(), sheet);
        }
        items
    }

    /// Reads the LFOs of the PlfLfo `overrides`, whose lists are in the PlfLst at the start of `lists`. None:
    /// it ends early, and the LFOs from there on are missing.
    fn overrides(&mut self, overrides: &[u8], lists: &[u8], sheet: &Sheet) -> Option<()> {
        let count = u32_at(overrides, 0)? as usize;
        let lfos = bytes_at(overrides, 4, count.checked_mul(LFO)?)?.as_chunks::<LFO>().0;
        let named: HashSet<u32> = lfos.iter().take(MAX_LFOS).filter_map(|lfo| u32_at(lfo, 0)).collect();
        let definitions = self.definitions(lists, &named, sheet);
        let mut at = 4 + LFO * count;
        for lfo in lfos.iter().take(MAX_LFOS) {
            let definition = u32_at(lfo, 0).and_then(|lsid| definitions.get(&lsid)).copied();
            // LFOData: a character position, then an LFOLVL for each level it changes.
            at += 4;
            let (mut starts, mut levels, mut replaced) = ([None; LIST_LEVELS], vec![], [false; LIST_LEVELS]);
            let mut own = definition.map(|d| d.levels).unwrap_or_default();
            for _ in 0..*lfo.get(12)? {
                let flags = u32_at(overrides, at + 4)?;
                let index = (flags & 0xF) as usize;
                let mut start = start_at(overrides, at);
                at += 8;
                let lvl = if flags & 0x20 != 0 { Some(Lvl::read(overrides, &mut at)?) } else { None };
                if definition.is_none() || index >= LIST_LEVELS {
                    continue;
                }
                if let Some(lvl) = lvl
                    && let Some(replaced) = replaced.get_mut(index)
                    && !std::mem::replace(replaced, true)
                {
                    // The start of a level that is replaced is the new level's.
                    start = lvl.start();
                    let (level, place) = self.level(&lvl, index, sheet)?;
                    levels.push(level);
                    if let Some(slot) = own.get_mut(index) {
                        *slot = Some(place);
                    }
                }
                if flags & 0x10 != 0
                    && let Some(slot) = starts.get_mut(index)
                {
                    *slot = slot.or(Some(start));
                }
            }
            let num = definition.and_then(|d| self.lists.instance(d.num, starts, levels));
            self.instances.push(num.map(|num| Instance { num, levels: own }));
        }
        Some(())
    }

    /// Reads the lists of the PlfLst at the start of `lists` whose identifiers are in `named`: by those, each
    /// one's place among the definitions and its levels. The ones from a damaged one on are missing.
    fn definitions(&mut self, lists: &[u8], named: &HashSet<u32>, sheet: &Sheet) -> HashMap<u32, Instance> {
        let mut found = HashMap::new();
        let count = u16_at(lists, 0).map_or(0, usize::from);
        let mut at = 2 + LSTF * count;
        for i in 0..count {
            let Some(lstf) = bytes_at(lists, 2 + LSTF * i, LSTF) else { break };
            let lsid = u32_at(lstf, 0).filter(|lsid| named.contains(lsid) && !found.contains_key(lsid));
            // fSimpleList: it has one level.
            let simple = lstf.get(26).is_some_and(|flags| flags & 1 != 0);
            let (mut levels, mut places) = (vec![], Levels::default());
            for (index, place) in places.iter_mut().enumerate().take(if simple { 1 } else { LIST_LEVELS }) {
                let Some(lvl) = Lvl::read(lists, &mut at) else { return found };
                if lsid.is_some() {
                    let Some((level, own)) = self.level(&lvl, index, sheet) else { return found };
                    levels.push(level);
                    *place = Some(own);
                }
            }
            if let Some(lsid) = lsid {
                let Some(num) = self.lists.define(levels) else { return found };
                found.insert(lsid, Instance { num, levels: places });
            }
        }
        found
    }

    /// Level `index` of a list as `lvl` gives it, and the place of the rest of its formatting in
    /// [`Self::levels`]. None: it is past the bytes kept.
    fn level(&mut self, lvl: &Lvl, index: usize, sheet: &Sheet) -> Option<(Level, usize)> {
        if !self.lists.keep(size_of::<Formatting>() + lvl.papx.len()) {
            return None;
        }
        let chars = Direct::of(lvl.chpx, sheet).over_style(sheet);
        self.levels.push(Formatting { papx: lvl.papx.to_vec(), chars, picture: has_picture(lvl.chpx) });
        Some((lvl.level(index, &chars), self.levels.len() - 1))
    }

    /// The place in its list of a paragraph with formatting `para`; None when it is in none.
    fn place(&self, para: &Para) -> Option<Place> {
        let lfo = para.ilfo.unsigned_abs();
        if lfo == NO_LFO || para.ilvl == SKIPPED {
            return None;
        }
        let instance = self.instances.get(usize::from(lfo).checked_sub(1)?).copied().flatten();
        Some(Place { instance, level: para.ilvl.into() })
    }

    /// The formatting of the level at `place`.
    fn formatting(&self, place: Place) -> Option<&Formatting> {
        self.levels.get(place.instance?.levels.get(place.level).copied().flatten()?)
    }

    /// Gives the paragraph formatting `para` that of its list level at `place`.
    fn indent(&self, para: &mut Para, place: Place) {
        let Some(own) = self.formatting(place) else { return };
        let keeps_indent = para.ilfo < 0;
        each_prl(&own.papx, |sprm, op| match sprm {
            0x840F | 0x845E | 0x8411 | 0x8460 if keeps_indent => {}
            0x840F | 0x845E => {
                // What was added to the indent before is replaced with it.
                (para.nest80, para.nest) = (None, None);
                para.set(sprm, op);
            }
            0x840E | 0x845D | 0x8411 | 0x8460 | 0x2403 | 0x2461 | 0xA413 | 0xA414 => para.set(sprm, op),
            _ => {}
        });
    }

    /// A story ends: every list starts again in the next one.
    pub(super) fn end_story(&mut self) {
        self.lists.start_again();
        (self.numbered, self.marked, self.joined) = (None, false, false);
    }

    /// The mark of the paragraph being read is left out, when `mark` is set.
    pub(super) fn leave_out(&mut self, mark: bool) {
        self.joined = mark;
    }

    /// Whether the paragraph being read has its marker.
    pub(super) fn is_marked(&self) -> bool {
        self.marked
    }

    /// Whether the font of number `font` is a symbol font that lists know.
    fn is_symbol_font(&self, font: Option<u16>) -> bool {
        font.and_then(|f| self.fonts.get(usize::from(f))).is_some_and(|name| symbol_font(name).is_some())
    }

    /// Are font numbers `a` and `b` one font, whose name can be in other capitals?
    fn same_font(&self, a: Option<u16>, b: Option<u16>) -> bool {
        let name = |font: Option<u16>| font.and_then(|f| self.fonts.get(usize::from(f)));
        a == b || name(a).zip(name(b)).is_some_and(|(a, b)| a.to_lowercase() == b.to_lowercase())
    }

    /// What was changed in the markers placed, and the lists left out.
    pub(super) fn warnings(&self) -> Vec<String> {
        let mut out = self.lists.warnings("Word document");
        if self.picture_bullets {
            out.push("the Word document's picture bullets were left out, and the characters it has for them were placed".into());
        }
        if self.unread {
            out.push("the Word document's list numbers, bullets and list indents that can't be read were left out".into());
        }
        out
    }
}

impl Reader<'_> {
    /// Starts to read a paragraph with formatting `para`, whose text has the formatting `base` before any of
    /// its own. True: it is in a list, and [`Self::set_mark`] gives its mark.
    pub(super) fn begin_paragraph(&mut self, para: Para, base: Chars) -> bool {
        let joined = std::mem::take(&mut self.items.joined);
        // A covered cell's paragraphs aren't placed, and a row's mark is no paragraph.
        let counted = !self.cells.cover(self.at) && !para.row_end;
        if joined && counted && self.items.marked {
            // The line keeps the marker it starts with and the indents that go with it.
            let Para { align, before, after, row_end, cell_end, in_table, ilfo, ilvl, rtl, .. } = para;
            let line = self.para;
            self.para = Para { align, before, after, row_end, cell_end, in_table, ilfo, ilvl, rtl: line.rtl.or(rtl), ..line };
            self.items.numbered = None;
            return false;
        }
        let place = self.items.place(&para).filter(|_| counted);
        self.para = para;
        (self.items.numbered, self.items.base, self.items.marked) = (place, base, false);
        place.is_some()
    }

    /// The paragraph being read, which is in a list, ends with a mark in formatting `mark`. Outside a table it
    /// takes the indents of its list level. `in_cell`: its line ends a table's cell, so it is in a table, also
    /// when its properties don't say so.
    pub(super) fn set_mark(&mut self, mark: Chars, in_cell: bool) {
        self.items.mark = mark;
        self.para.in_table |= in_cell;
        if let Some(place) = self.items.numbered.filter(|_| !self.para.in_table) {
            self.items.indent(&mut self.para, place);
        }
    }

    /// Does the line that the paragraph `paragraph` of `text` starts end with a cell's or a row's mark? `text`
    /// ends with the story, and `para`, `base` and `mark` are the formatting of that paragraph, its text and its
    /// mark. A mark that is hidden, deleted or in a field that is left out ends nothing: the line goes on in the
    /// next paragraph. The line's paragraphs are looked at once, whichever of them asks. The pieces' properties
    /// applied are taken from `prl_left`.
    pub(super) fn line_in_cell(
        &mut self,
        text: &[Char],
        mut paragraph: Range<usize>,
        (mut para, mut base, mut mark): (Para, Chars, Chars),
        formats: &mut Formats,
        prl_left: &mut usize,
        cmd: &str,
    ) -> Result<bool> {
        let (line_end, in_cell) = self.items.line;
        if paragraph.start < line_end {
            return Ok(in_cell);
        }
        // Nothing of the story is looked at again after an error.
        self.items.line = (text.len(), false);
        // The fields open, as `Reader::character` keeps them.
        let (mut fields, mut overflow) = (self.fields.clone(), self.field_overflow);
        loop {
            let segment = text.get(paragraph.clone()).unwrap_or_default();
            let mut read = None;
            for ch in segment.iter().filter(|ch| matches!(ch.0, '\u{13}'..='\u{15}')) {
                let key = formats.key(ch);
                let deleted = match read {
                    Some((of, deleted)) if of == key => deleted,
                    _ => self.chars(key, &base, formats, prl_left, cmd)?.deleted,
                };
                read = Some((key, deleted));
                if deleted {
                    continue;
                }
                match ch.0 {
                    '\u{13}' if fields.len() < MAX_FIELDS && overflow == 0 => fields.push(true),
                    '\u{13}' => overflow += 1,
                    '\u{14}' if overflow == 0 => {
                        if let Some(instructions) = fields.last_mut() {
                            *instructions = false;
                        }
                    }
                    '\u{15}' if overflow > 0 => overflow -= 1,
                    '\u{15}' => {
                        fields.pop();
                    }
                    _ => {}
                }
            }
            let Some(last) = segment.last() else { return Ok(false) };
            let shown = !mark.hidden && !mark.deleted && overflow == 0 && !fields.contains(&true);
            // Of the marks in a covered cell, only the last one is not left out with it.
            let covered = self.cells.ends_after(paragraph.end - 1) == Some(false);
            let ended = formats.ends(last) && shown && !covered;
            if ended || paragraph.end >= text.len() {
                let of_table = last.0 == '\u{7}' || (last.0 == '\r' && (para.cell_end || para.row_end));
                self.items.line = (paragraph.end, ended && of_table);
                return Ok(ended && of_table);
            }
            paragraph = paragraph.end..formats.paragraph_end(text, paragraph.end);
            let Some(last) = text.get(paragraph.end - 1) else { return Ok(false) };
            (para, base) = self.paragraph_with(last, formats, prl_left, cmd)?;
            mark = self.chars(formats.key(last), &base, formats, prl_left, cmd)?;
        }
    }

    /// Is there text on the line, or in the cell, being written?
    fn in_line(&self) -> bool {
        !self.cell_tab && self.spans.last().is_some_and(|(s, _)| !s.ends_with('\n'))
    }

    /// The first character of the line being written and its font's number; None before its text.
    fn line_start(&self) -> Option<(char, Option<u16>)> {
        let mut start = None;
        for (s, chars) in self.spans.iter().rev() {
            let line = s.rsplit('\n').next().unwrap_or_default();
            start = line.chars().next().map(|c| (c, chars.font)).or(start);
            if line.len() < s.len() {
                break;
            }
        }
        start
    }

    /// Has the character `c` in font number `font` a font with other characters in place of digits and
    /// letters?
    fn in_symbol_font(&self, c: char, font: Option<u16>) -> bool {
        matches!(c, '\u{F000}'..='\u{F0FF}')
            || self.items.is_symbol_font(font)
            || font.and_then(|f| self.fonts.get(usize::from(f))).is_some_and(|f| f.symbols)
    }

    /// Places the marker of the paragraph being read, if it is in a list and its marker isn't placed yet,
    /// before its first character, which `first` gives with its font's number (None: at the end of a paragraph
    /// without text). A marker that would be text in the middle of a line, after a mark that is left out, is
    /// left out.
    pub(super) fn marker(&mut self, first: Option<(char, Option<u16>)>) {
        let Some(place) = self.items.numbered.take() else { return };
        let own = self.items.formatting(place).map(|own| (own.chars, own.picture));
        let Some(((chars, picture), Instance { num, .. })) = own.zip(place.instance) else {
            self.items.unread = true;
            return;
        };
        let mark_font = self.items.mark.font;
        let Some(m) = self.items.lists.marker(num, place.level, mark_font.map(usize::from), &self.items.fonts) else { return };
        let in_table = self.para.in_table;
        self.items.marked = true;
        if m.text.is_empty() {
            // The characters of a picture bullet can be blank.
            self.items.picture_bullets |= picture && first.is_some() && m.run.hidden != Some(true);
            // The tab after a blank marker takes the first line's text to the start indent.
            if !in_table && m.suffix == "\t" {
                self.para.first = self.para.first.max(0);
            }
            return;
        }
        // A list draws its number in the font of the line's first character, where a symbol font has other
        // characters. The number is text then, unless it is in that font anyway.
        let list = m.list.filter(|_| !in_table);
        let start = if list.is_some() { self.line_start().or(first) } else { None };
        let own_font = m.run.font.and_then(|f| u16::try_from(f).ok()).or(mark_font);
        let symbols = start.is_some_and(|(c, font)| !self.items.same_font(font, own_font) && self.in_symbol_font(c, font));
        if list.is_some_and(|l| l.number.is_none() || !symbols) {
            // A list draws no marker in a line without text.
            if start.is_some() {
                self.items.lists.tell(m.changed);
                self.items.picture_bullets |= picture;
            }
            // A paragraph with a marker is left to right unless it says otherwise, whatever script its text
            // starts in, so that its marker is on that side.
            self.para.rtl = self.para.rtl.or(Some(false));
            (self.para.list, self.para.right_marker) = (list, m.right);
            return;
        }
        if self.in_line() {
            // The line has no marker to hang before the start indent.
            if !in_table {
                self.para.first = self.para.first.max(0);
            }
            return;
        }
        if in_table || first.is_some() {
            self.items.lists.tell(m.changed);
            self.items.picture_bullets |= picture;
            self.marker_text(&m, chars, first.is_some());
        }
    }

    /// Places the marker `m`, whose level's character properties do `change`, as text at the start of the
    /// line. `before_text`: the paragraph's text follows it.
    fn marker_text(&mut self, m: &Marker, change: CharsChange, before_text: bool) {
        let in_table = self.para.in_table;
        let rtl = self.para.rtl == Some(true);
        // In right-aligned type a tab would leave the marker at the left edge, away from its text, and in a
        // right-to-left paragraph its width would follow the length of the text.
        let spaced = in_table || rtl || matches!(self.para.align, Align::Right | Align::End);
        if !in_table {
            self.para.rtl = Some(rtl);
            self.para.marker_tab = m.suffix == "\t" && !spaced;
            self.para.right_marker = m.right && self.para.marker_tab;
            // Only a list's first line hangs at the right of a right-to-left paragraph.
            if rtl {
                self.para.first = self.para.first.max(0);
            }
        }
        let mut chars = self.items.mark;
        if m.not_in_mark_font {
            chars.font = self.items.base.font.filter(|&f| !self.items.is_symbol_font(Some(f)));
        }
        // The marker isn't underlined, hidden or deleted like the paragraph's mark.
        let font = m.run.font.and_then(|f| u16::try_from(f).ok());
        let chars = chars.with(&CharsChange { font, ..change });
        self.seen.unread_sizes |= chars.unread_size;
        let chars = Chars {
            underline: change.underline.unwrap_or_default(),
            hidden: false,
            deleted: false,
            special: false,
            symbol: None,
            location: None,
            data: false,
            picture: None,
            unread_size: false,
            ..chars
        };
        if std::mem::take(&mut self.cell_tab) {
            self.push('\t', chars);
        }
        let suffix = match m.suffix {
            _ if !before_text => "",
            "\t" if spaced => " ",
            s => s,
        };
        for c in m.text.chars().chain(suffix.chars()) {
            self.push(c, chars);
        }
    }
}
