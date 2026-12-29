//! The merged cells of the tables in a Word 97-2003 document, by the rule of a `.docx` document
//! ([`super::super::docx`]): the text of a set of merged cells is that of its first cell, and the
//! others are covered.
//!
//! - A row's mark, after its cells, has their definitions (\[MS-DOC\] §2.4.3). `sprmTDefTable` gives
//!   each cell's edges and, in its TC80, whether it is merged with the cell before it (`horzMerge`) or
//!   above it (`vertMerge`). `sprmTInsert`, `sprmTDelete` and `sprmTDxaCol` change the cells, and
//!   `sprmTMerge`, `sprmTSplit` and `sprmTVertMerge` how they are merged.
//! - The first cell of a set merged across has a `horzMerge` of 2 or 3 and the others 1 (§2.9.317), or 1 and
//!   2 in the older specification of the format, whose names for the bits are `fFirstMerged` and `fMerged`.
//!   The value that starts a row's sets says which. A row with sets that start with either has no cells
//!   merged across by its `sprmTDefTable`.
//! - A covered cell's own contents are not rendered (§2.9.317, §2.9.342), so its text, its inline
//!   pictures and the rows of the tables in it are left out. The fields that begin or end in it still
//!   do. A cell merged into the one before it is no cell of its own and adds no tab, and one merged into
//!   the cell above it is blank.
//! - The cell above is the one with the same edges. A cell that continues no set keeps its contents, and
//!   the cells after it can continue the set that it starts.
//! - A nested table's cells and rows end with paragraph marks that say so, and `sprmPItap` is how deep
//!   they are. A table ends at a paragraph that is less deep, unless one of its rows has begun.
//! - A cell whose mark is deleted starts no set: the cell after it starts the rest of a set merged across.
//!   The first cell of a set merged across that the set above covers, with the edges of all its cells,
//!   stays in it when it is deleted, so that the set goes on below. A row whose mark is deleted is no row
//!   of its table: the cells above and below it are next to each other, as they are when the marks of all
//!   its cells are deleted.
//! - The cells of a row merge only when it has as many of them as definitions. A definition whose
//!   operand is damaged, or that names a cell the row doesn't have, is not read. After a damaged
//!   `sprmTDefTable`, no property but another `sprmTDefTable` defines cells.
//! - `sprmTDxaLeft` is not read: a row without `sprmTDefTable` starts at 0, so its cells can have other
//!   edges than the ones above, and keep their text.
//! - The definitions that `sprmPTableProps` puts in the `Data` stream are not read.
//!   §2.4.3 has `sprmTDefTable` stand beside `sprmPTableProps` for the applications that don't read it.
//!   Neither are those in a piece's properties, which hold for its text and paragraphs (§2.4.6.1,
//!   §2.4.6.2).
//!
//! That the rows of tables nested deeper than [`MAX_NESTED`], and those after [`MAX_READ`] bytes of
//! properties, keep the text of all their cells is VectorCraft's own rule. So are that the cell above is
//! the one with the same edges, that the value that starts a row's sets says which specification its
//! `horzMerge` values follow, what deleted cells and rows do to a set, that tables without a paragraph
//! between them are one, and that a floating picture or a text box anchored in a covered cell, and a note
//! referred to in one, are left out with it.
//!
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/5b45f0e7-7760-4fdb-af88-0146de2feb4c>
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/b39a6648-501c-4361-8366-4f042f579469>
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/de06ec41-a0ac-4046-9096-cdfaa0091ad9>
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/11bf5b1c-943f-421d-bbf3-39088cd1b8dd>
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/1af35534-516e-4b58-986e-f2084bd6d56f>
//! - The older specification:
//!   <https://download.microsoft.com/download/0/b/e/0be8bdd7-e5e8-422a-abfd-4342ed7ad886/word97-2007binaryfileformat(doc)specification.pdf>

use std::cmp::Reverse;
use std::ops::Range;

use super::{Char, Chars, Direct, MAX_PARAGRAPHS, Part, Reader, Run, boxes, each_prl, limits, notes, past, run_at, u16_at, u32_at};

/// The most cells a row can have.
const MAX_CELLS: usize = 63;
/// The deepest nesting of tables whose cells are merged.
const MAX_NESTED: usize = 64;
/// The most bytes of the marks' properties read for the cells' definitions, for each chunk of the file. The marks of a document can
/// share their properties, which are read for each mark.
const MAX_READ: usize = 64 << 20;
/// The size of a TC80.
const TC80: usize = 20;

/// A cell's place in a set of cells merged in one direction.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Merge {
    /// In no set.
    #[default]
    No,
    First,
    /// In the set of the cell before it.
    Next,
}

/// A cell's definition.
#[derive(Clone, Copy, Debug, Default)]
struct Cell {
    /// In twips.
    width: i32,
    across: Merge,
    down: Merge,
}

/// The left and right edges of a cell or a set of cells, in twips.
type Edges = (i32, i32);

/// The definitions of a row's cells.
#[derive(Default)]
struct Row {
    /// The left edge of the first cell.
    left: i32,
    cells: Vec<Cell>,
    /// The last `sprmTDefTable` is damaged. The row then has no cells, and the properties that change
    /// cells add none.
    damaged: bool,
}

impl Row {
    /// The definitions of a TDefTableOperand; None when it is damaged. A cell without a TC80 has the
    /// default one, but an operand that ends in a cell's TC80 is damaged, and so is one whose edges go back.
    fn of(op: &[u8]) -> Option<Self> {
        let count = usize::from(*op.get(2)?);
        if count > MAX_CELLS {
            return None;
        }
        let edge = |i: usize| u16_at(op, 3 + 2 * i).map(|v| i32::from(v as i16));
        let tcs = op.get(3 + 2 * (count + 1)..)?;
        if tcs.len() < TC80 * count && !tcs.len().is_multiple_of(TC80) {
            return None;
        }
        let tcgrf = |i: usize| u16_at(tcs, TC80 * i).unwrap_or_default();
        let next = next_across((0..count).map(|i| tcgrf(i) & 3));
        let mut cells = Vec::with_capacity(count);
        for i in 0..count {
            let tcgrf = tcgrf(i);
            let across = match (tcgrf & 3, next) {
                (0, _) | (_, None) => Merge::No,
                (merge, Some(next)) if merge == next => Merge::Next,
                _ => Merge::First,
            };
            // A cell can have no width.
            let width = edge(i + 1)? - edge(i)?;
            if width < 0 {
                return None;
            }
            cells.push(Cell { width, across, down: vertical((tcgrf >> 5) & 3) });
        }
        Some(Self { left: edge(0)?, cells, damaged: false })
    }

    /// The cells an ItcFirstLim names; None when the row doesn't have them.
    fn range(&self, first: u8, limit: u8) -> Option<Range<usize>> {
        let range = usize::from(first)..usize::from(limit);
        (range.start <= range.end && range.end <= self.cells.len()).then_some(range)
    }

    /// Applies the table property `sprm` with operand `op`.
    fn set(&mut self, sprm: u16, op: &[u8]) {
        match (sprm, op) {
            (0xD608, _) => *self = Self::of(op).unwrap_or_else(|| Self { damaged: true, ..Self::default() }),
            _ if self.damaged => {}
            // sprmTInsert.
            (0x7621, &[first, count, low, high]) => {
                let (at, count) = (usize::from(first), usize::from(count));
                if at <= self.cells.len() && self.cells.len() + count <= MAX_CELLS {
                    let cell = Cell { width: i32::from(u16::from_le_bytes([low, high])), ..Cell::default() };
                    self.cells.splice(at..at, std::iter::repeat_n(cell, count));
                }
            }
            // sprmTDelete.
            (0x5622, &[first, limit]) => {
                if let Some(range) = self.range(first, limit) {
                    self.cells.drain(range);
                }
            }
            // sprmTDxaCol.
            (0x7623, &[first, limit, low, high]) => {
                let width = i32::from(u16::from_le_bytes([low, high]));
                self.each(first, limit, |_, cell| cell.width = width);
            }
            // sprmTMerge and sprmTSplit.
            (0x5624, &[first, limit]) => self.each(first, limit, |i, cell| cell.across = if i == 0 { Merge::First } else { Merge::Next }),
            (0x5625, &[first, limit]) => self.each(first, limit, |_, cell| cell.across = Merge::No),
            // sprmTVertMerge.
            (0xD62B, &[at, flags]) => {
                if let Some(cell) = self.cells.get_mut(usize::from(at)) {
                    cell.down = vertical(u16::from(flags));
                }
            }
            _ => {}
        }
    }

    /// Calls `f` with each cell from `first` to the one before `limit`, and its place among them.
    fn each(&mut self, first: u8, limit: u8, f: impl Fn(usize, &mut Cell)) {
        let range = self.range(first, limit).unwrap_or_default();
        for (i, cell) in self.cells.iter_mut().skip(range.start).take(range.len()).enumerate() {
            f(i, cell);
        }
    }
}

/// The `horzMerge` that a cell merged into the one before it has, by the values `merges` of the row's
/// cells: 1 when 2 or 3 starts the sets, and 2 when 1 does. None: some sets start with 1 and some don't.
fn next_across(merges: impl Iterator<Item = u16>) -> Option<u16> {
    let (mut before, mut ones, mut others) = (0, false, false);
    for merge in merges {
        if before == 0 {
            ones |= merge == 1;
            others |= merge > 1;
        }
        before = merge;
    }
    match (ones, others) {
        (true, true) => None,
        (true, false) => Some(2),
        _ => Some(1),
    }
}

/// The merge a VerticalMergeFlag gives.
fn vertical(flag: u16) -> Merge {
    match flag {
        1 => Merge::Next,
        3 => Merge::First,
        _ => Merge::No,
    }
}

/// What a paragraph's mark says of the tables it is in.
#[derive(Default)]
struct Mark {
    row_end: bool,
    /// It ends a cell of a nested table.
    cell_end: bool,
    in_table: bool,
    /// How deep it is in tables, for one that is in a table.
    depth: i32,
    /// The definitions of the row it ends.
    row: Row,
}

impl Mark {
    /// Applies the properties of `grpprl`.
    fn read(&mut self, grpprl: &[u8]) {
        each_prl(grpprl, |sprm, op| {
            let on = op.first().is_some_and(|v| *v != 0);
            match sprm {
                0x2416 => self.in_table = on,
                0x2417 | 0x244C => self.row_end = on,
                0x244B => self.cell_end = on,
                0x6649 => self.depth = u32_at(op, 0).map_or(self.depth, |v| v as i32),
                0x664A => self.depth = self.depth.saturating_add(u32_at(op, 0).map_or(0, |v| v as i32)),
                _ => self.row.set(sprm, op),
            }
        });
    }

    /// How deep the paragraph is in tables; 0: it is in none.
    fn depth(&self) -> usize {
        if self.in_table { usize::try_from(self.depth).unwrap_or_default().max(1) } else { 0 }
    }
}

/// The text of a covered cell, with its mark.
struct Covered {
    text: Range<usize>,
    /// The cell above covers it: it is blank. Otherwise the one before it does, and it is no cell.
    blank: bool,
}

/// A cell of the row being read that has ended.
struct Ended {
    text: Range<usize>,
    /// Its mark is deleted.
    deleted: bool,
}

/// A cell of a row that has ended.
struct Placed {
    ended: Ended,
    cell: Cell,
    edges: Edges,
    /// The right edge of a set merged across the row that starts with it.
    end: i32,
}

/// The table being read at one depth.
#[derive(Default)]
struct Table {
    /// Where the cell being read starts.
    start: usize,
    /// The cells of the row that have ended.
    ended: Vec<Ended>,
    /// The edges of the last row's cells that are in a set with the cells above or below them, from the
    /// left on.
    sets: Vec<Edges>,
}

impl Table {
    /// Ends the row, whose cells `row` defines: the covered ones.
    fn merge(&mut self, row: &Row) -> Vec<Covered> {
        let ended = std::mem::take(&mut self.ended);
        let above = std::mem::take(&mut self.sets);
        let mut covered = vec![];
        // With another number of cells than of definitions, which one each cell has isn't known.
        if ended.len() != row.cells.len() {
            return covered;
        }
        let all_deleted = ended.iter().all(|cell| cell.deleted);
        let mut right = row.left;
        let mut placed: Vec<Placed> = ended
            .into_iter()
            .zip(&row.cells)
            .map(|(ended, &cell)| {
                let left = right;
                right = left.saturating_add(cell.width);
                Placed { ended, cell, edges: (left, right), end: right }
            })
            .collect();
        let mut next = None;
        for Placed { cell, end, .. } in placed.iter_mut().rev() {
            *end = next.filter(|_| cell.across != Merge::No).unwrap_or(*end);
            next = (cell.across == Merge::Next).then_some(*end);
        }
        let mut left_above = above.iter().peekable();
        let mut covers = |down: Merge, edges: Edges| {
            // A cell can have no width: a set at its own edges is not before it.
            while left_above.next_if(|set| set.1 <= edges.0 && **set != edges).is_some() {}
            down == Merge::Next && left_above.peek().is_some_and(|set| **set == edges)
        };
        // Whether the cell before is in a set merged across, and whether the cells of a set that the one
        // above covers have all been deleted so far, so that the next one is its blank cell.
        let (mut in_set, mut blank) = (false, false);
        for Placed { ended, cell, edges: own, end } in placed {
            if in_set && cell.across == Merge::Next {
                covered.push(Covered { text: ended.text, blank });
                blank &= ended.deleted;
                continue;
            }
            let set = (own.0, end);
            // Its own edges first: they can be those of a set without a width, which is before the others.
            let alone = ended.deleted && (covers(cell.down, own) || !covers(cell.down, set));
            let edges = if alone { own } else { set };
            let continues = covers(cell.down, edges);
            if continues || (cell.down != Merge::No && !ended.deleted) {
                self.sets.push(edges);
            }
            if continues {
                covered.push(Covered { text: ended.text, blank: true });
            }
            in_set = cell.across != Merge::No && edges == set && (continues || !ended.deleted);
            blank = continues && ended.deleted;
        }
        if all_deleted {
            self.sets = above;
        }
        covered
    }
}

/// Finds the covered cells of a story.
#[derive(Default)]
struct Scan {
    /// The tables around the text being read, the outermost one first.
    tables: Vec<Table>,
    covered: Vec<Covered>,
}

impl Scan {
    /// The table at `depth`, from 1, whose first cell starts at `start` when it is a new one. None: it is
    /// no table, or nested too deep.
    fn table(&mut self, depth: usize, start: usize) -> Option<&mut Table> {
        let at = depth.checked_sub(1).filter(|_| depth <= MAX_NESTED)?;
        while self.tables.len() < depth {
            self.tables.push(Table { start, ..Table::default() });
        }
        self.tables.get_mut(at)
    }

    /// The paragraph `text` ends a cell of the table at `depth`; `deleted`: its mark is deleted.
    fn end_cell(&mut self, depth: usize, text: Range<usize>, deleted: bool) {
        self.tables.truncate(depth);
        if let Some(table) = self.table(depth, text.start) {
            let start = std::mem::replace(&mut table.start, text.end);
            // One more than a row can have definitions is enough for it to merge none.
            if table.ended.len() <= MAX_CELLS {
                table.ended.push(Ended { text: start..text.end, deleted });
            }
        }
    }

    /// The paragraph `text` ends a row of the table at `depth`, whose cells `row` defines; None: the row
    /// is deleted, so it is none of the table's.
    fn end_row(&mut self, depth: usize, text: Range<usize>, row: Option<&Row>) {
        self.tables.truncate(depth);
        if let Some(table) = self.table(depth, text.start) {
            table.start = text.end;
            if let Some(row) = row {
                let covered = table.merge(row);
                self.covered.extend(covered);
            } else {
                table.ended.clear();
            }
        }
    }

    /// Another paragraph, `depth` deep in tables, starts at `start`.
    fn paragraph(&mut self, depth: usize, start: usize) {
        // A row's paragraphs should say how deep they are, but some may not: no table ends in its row.
        let in_rows = self.tables.iter().rposition(|table| !table.ended.is_empty()).map_or(0, |at| at + 1);
        self.tables.truncate(depth.max(in_rows));
        self.table(depth, start);
    }

    /// The covered cells, from the first on, without the ones in others.
    fn finish(mut self) -> Vec<Covered> {
        self.covered.sort_unstable_by_key(|cell| (cell.text.start, Reverse(cell.text.end)));
        let mut end = 0;
        self.covered.retain(|cell| {
            let outside = cell.text.start >= end;
            if outside {
                end = cell.text.end;
            }
            outside
        });
        self.covered
    }
}

/// The covered cells of the story a [`Reader`] reads.
#[derive(Default)]
pub(super) struct Cells {
    covered: Vec<Covered>,
    /// The first of them that doesn't end before the character being read.
    next: usize,
    /// Where the last cell or paragraph whose mark is not left out ends, or the last cell of its set that
    /// has been read.
    marked: usize,
    /// Where the last story they have been looked for in ends.
    found: usize,
    /// The marks read for them, and the bytes of their properties.
    marks: usize,
    read: usize,
}

impl Cells {
    /// The covered cell that has character `at` of the text, which is after the last one asked for.
    fn at(&mut self, at: usize) -> Option<&Covered> {
        while self.covered.get(self.next).is_some_and(|cell| cell.text.end <= at) {
            self.next += 1;
        }
        self.covered.get(self.next).filter(|cell| cell.text.start <= at)
    }

    /// Is character `at` of the text, which is not before the last one asked for, in a covered cell?
    pub(super) fn cover(&mut self, at: usize) -> bool {
        self.at(at).is_some()
    }

    /// Does the covered cell with character `at` of the text, which is not before the last one asked for, end
    /// after it? None: the character is in no covered cell.
    pub(super) fn ends_after(&self, at: usize) -> Option<bool> {
        let left = self.covered.get(self.next..).unwrap_or_default();
        let cell = left.get(left.partition_point(|cell| cell.text.end <= at))?;
        (cell.text.start <= at).then_some(cell.text.end == at + 1)
    }
}

impl Reader<'_> {
    /// Finds the covered cells of the story `story` of `text`, unless they have been found: before its
    /// text is read, since a row's definitions come after its cells. `chpx` and `papx` are the runs of
    /// character and paragraph properties, and `ends` tells the characters that end a paragraph.
    pub(super) fn find_covered_cells(&mut self, text: &[Char], story: Range<usize>, chpx: &[Run], papx: &[Run], ends: impl Fn(&Char) -> bool) {
        if story.start < self.cells.found {
            return;
        }
        self.cells.found = story.end;
        let mut start = story.start;
        let chars = text.get(story).unwrap_or_default();
        // Every table has a cell mark, nested ones that of the cell they are in.
        if !chars.iter().any(|ch| ch.0 == '\u{7}') {
            return;
        }
        let mut scan = Scan::default();
        for (at, ch) in (start..).zip(chars) {
            if !ends(ch) {
                continue;
            }
            // No more marks are read than a document can have paragraphs.
            self.cells.marks += 1;
            if past(self.cells.marks, MAX_PARAGRAPHS) {
                break;
            }
            let mark = self.table_mark(ch, papx);
            if limits::left_out(self.cells.read, MAX_READ) {
                break;
            }
            let paragraph = start..at + 1;
            start = at + 1;
            let deleted = (ch.0 == '\u{7}' || mark.row_end || mark.cell_end) && self.deleted(ch, chpx, papx);
            let row = (!deleted).then_some(&mark.row);
            match ch.0 {
                '\u{7}' if mark.row_end => scan.end_row(1, paragraph, row),
                '\u{7}' => scan.end_cell(1, paragraph, deleted),
                '\r' if mark.row_end => scan.end_row(mark.depth().max(2), paragraph, row),
                '\r' if mark.cell_end => scan.end_cell(mark.depth().max(2), paragraph, deleted),
                _ => scan.paragraph(mark.depth(), paragraph.start),
            }
        }
        (self.cells.covered, self.cells.next) = (scan.finish(), 0);
    }

    /// What the mark `ch` says of the tables it is in.
    fn table_mark(&mut self, ch: &Char, papx: &[Run]) -> Mark {
        let run = run_at(papx, ch.1).and_then(|i| papx.get(i));
        let (style, _) = self.sheet.paragraph_style(run.map_or(0, |r| r.istd));
        let mut mark = Mark { row_end: style.row_end, cell_end: style.cell_end, ..Mark::default() };
        if let Some(r) = run {
            self.cells.read += r.grpprl.len();
            mark.read(&r.grpprl);
        }
        if let Some(m) = self.modifier(ch.3) {
            self.cells.read += m.para.len();
            mark.read(&m.para);
        }
        mark
    }

    /// Is the mark `ch` deleted, in the formatting that [`Reader::read`] gives it?
    fn deleted(&mut self, ch: &Char, chpx: &[Run], papx: &[Run]) -> bool {
        let modifier = self.modifier(ch.3);
        // What its paragraph's style says, or the style that its piece gives the paragraph.
        let paragraph = run_at(papx, ch.1).and_then(|i| papx.get(i));
        let (para, mut base) = self.sheet.paragraph_style(paragraph.map_or(0, |r| r.istd));
        if let Some(m) = modifier.as_ref().filter(|m| !m.para.is_empty()) {
            // `table_mark` has counted the bytes of both.
            (_, base) = self.modified(paragraph, para, base, &m.para);
        }
        let run = run_at(chpx, ch.1).and_then(|i| chpx.get(i));
        self.cells.read += run.map_or(0, |r| r.grpprl.len());
        let own = run.map_or_else(Direct::default, |r| Direct::of(&r.grpprl, self.sheet));
        let direct = match modifier {
            Some(m) if m.listed.is_empty() => own.followed_by(&m.chars, self.sheet),
            Some(m) => {
                self.cells.read += m.listed.len();
                self.listed(own, &base, &m.listed)
            }
            None => own,
        };
        base.with(&direct.over_style(self.sheet)).deleted
    }

    /// Is the anchor of the text box, or the reference of the note, `part` in a covered cell?
    pub(super) fn in_covered_cell(&self, part: Part) -> bool {
        match part {
            Part::TextBox { kind, index } => self.boxes.get(kind).and_then(|b| b.get(index)).is_some_and(|b| b.covered),
            Part::Note { kind, index } => self.notes.get(kind).and_then(|n| n.get(index)).is_some_and(|n| n.covered),
            Part::Main | Part::Header => false,
        }
    }

    /// Is the character being read, `c` in formatting `chars`, left out with the covered cell it is in? The
    /// characters of a field are not, and the mark of a blank cell ends it.
    pub(super) fn covered(&mut self, c: char, chars: &Chars) -> bool {
        // A mark that is left out ends no cell.
        let marks = matches!(c, '\r' | '\u{7}') && !chars.hidden && !chars.deleted && self.in_instructions == 0 && self.field_overflow == 0;
        let after = self.at + 1;
        let Some(cell) = self.cells.at(self.at) else {
            if marks {
                self.cells.marked = after;
            }
            return false;
        };
        let (start, ends, blank) = (cell.text.start, cell.text.end == after, cell.blank);
        // Any character can be a note's reference, also the start of a field.
        if matches!(self.part, Part::Main) {
            notes::cover(&mut self.notes, self.at);
        }
        if matches!(c, '\u{13}'..='\u{15}') {
            return false;
        }
        if c == '\u{8}' {
            self.boxes.iter_mut().for_each(|b| boxes::cover(b, self.at));
        }
        // A mark before this cell has ended the cell of its set.
        let ended = !blank && self.cells.marked == start;
        if ends && (marks || ended) {
            if blank {
                // It takes the formatting of the cell before it, and no line is drawn along its tab.
                let (para, mark) = self.cell_end.unwrap_or_else(|| self.sheet.paragraph_style(0));
                self.cell(para, Chars { underline: 0, strike: false, dstrike: false, ..mark });
            } else if !ended {
                // The marks of the cells before it in the set were left out, so this one ends the set's cell.
                self.cell(self.para, Chars { symbol: None, location: None, data: false, ..*chars });
            }
            self.cells.marked = after;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Modifier, Sheet};
    use std::borrow::Cow;

    use super::*;

    /// Where the covered cells start and end in the text of `before` paragraphs, which share the
    /// properties `shared`, and a table of one column and two rows whose cells are merged.
    fn covered(before: usize, shared: &[u8]) -> Vec<(usize, usize)> {
        covered_after('\r', 0, before, shared, &[])
    }

    /// As [`covered`], where the `before` paragraphs end with `mark` and have the piece properties `prm`,
    /// from `modifiers`.
    fn covered_after(mark: char, prm: u16, before: usize, shared: &[u8], modifiers: &[Modifier]) -> Vec<(usize, usize)> {
        // sprmPFInTable, sprmPFTtp, sprmTInsert and sprmTVertMerge.
        let row = |flag: u8| [0x16, 0x24, 1, 0x17, 0x24, 1, 0x21, 0x76, 0, 1, 0xE8, 0x03, 0x2B, 0xD6, 2, 0, flag];
        let (first, second) = (row(3), row(1));
        let marks = std::iter::repeat_n((mark, prm), before).chain([('\u{7}', 0); 4]);
        let text: Vec<Char> = marks.zip(0..).map(|((c, prm), fc)| (c, fc, 1, prm)).collect();
        let run = |start: usize, end: usize, grpprl| Run { start: start as u32, end: end as u32, istd: 0, grpprl: Cow::Borrowed(grpprl) };
        let papx = [run(0, before, shared), run(before + 1, before + 2, &first), run(before + 3, before + 4, &second)];
        let sheet = Sheet::default();
        let mut reader = Reader::new(&sheet, &[], modifiers);
        reader.find_covered_cells(&text, 0..text.len(), &[], &papx, |ch| matches!(ch.0, '\r' | '\u{7}'));
        reader.cells.covered.iter().map(|cell| (cell.text.start, cell.text.end)).collect()
    }

    #[test]
    fn no_cells_are_covered_after_the_most_bytes_of_properties() {
        // A sprmTDefTable without cells that fills 64 KB.
        let mut shared = vec![0u8; 1 << 16];
        shared[..4].copy_from_slice(&[0x08, 0xD6, 0xFD, 0xFF]);
        let most = MAX_READ / shared.len();
        assert_eq!(covered(most - 1, &shared), [(most + 1, most + 2)]);
        assert!(covered(most, &shared).is_empty());
    }

    #[test]
    fn the_paragraph_properties_of_a_row_mark_count_once() {
        let mut shared = vec![0u8; 1 << 16];
        shared[..4].copy_from_slice(&[0x08, 0xD6, 0xFD, 0xFF]);
        // The marks before the table end rows without cells, by the sprmPFTtp of their piece.
        let row_end = [0x17, 0x24, 1];
        let modifiers = [Modifier::of(&row_end)];
        let most = MAX_READ / (shared.len() + row_end.len());
        assert_eq!(covered_after('\u{7}', 1, most, &shared, &modifiers), [(most + 2, most + 3)]);
        assert!(covered_after('\u{7}', 1, most + 1, &shared, &modifiers).is_empty());
    }

    #[test]
    fn no_more_marks_are_read_than_a_document_can_have_paragraphs() {
        // The table has four marks.
        let most = MAX_PARAGRAPHS - 4;
        assert_eq!(covered(most, &[]), [(most + 2, most + 3)]);
        assert!(covered(most + 1, &[]).is_empty());
    }

    /// In a file of two chunks, more marks and more properties than one chunk has need free memory. Without it
    /// the cells keep their text.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn more_marks_and_properties_than_one_chunk_has_need_free_memory() {
        use vectorcraft_doc::source::with_free;

        use crate::text::MAX_TEXT;

        let read = |free: u64, before: usize, shared: &[u8]| {
            with_free(Some(free), None, || limits::reading(MAX_TEXT as u64 + 1, || Ok(covered(before, shared)))).map_err(|e| e.to_string())
        };
        let marks = MAX_PARAGRAPHS - 3;
        assert_eq!(read(1 << 40, marks, &[]), Ok(vec![(marks + 2, marks + 3)]));
        assert_eq!(read(0, marks, &[]), Ok(vec![]));
        // A sprmTDefTable without cells that fills 64 KB.
        let mut shared = vec![0u8; 1 << 16];
        shared[..4].copy_from_slice(&[0x08, 0xD6, 0xFD, 0xFF]);
        let most = MAX_READ / shared.len();
        assert_eq!(read(1 << 40, most, &shared), Ok(vec![(most + 2, most + 3)]));
        assert_eq!(read(0, most, &shared), Ok(vec![]));
    }
}
