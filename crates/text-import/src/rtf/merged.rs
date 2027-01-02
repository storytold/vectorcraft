//! The merged cells of the tables in an RTF file, read as the section "Table Definitions" of the Rich
//! Text Format (RTF) Specification 1.9.1 describes them, and the ends of cells and rows.
//!
//! - `\clmrg` merges a cell with the one before it in its row, and `\clvmrg` with the one above it.
//!   `\clmgf` and `\clvmgf` are the first cells of such sets, also in a cell that has both words.
//! - The contents of a set are those of its first cell, and the other cells are covered. A cell that
//!   continues a set to its left is no cell of its own and adds no tab, and one that continues a set
//!   above it is blank. The specification says that the contents of merged cells are merged, and not
//!   what a covered cell shows: these are VectorCraft's own rules.
//! - What a covered cell holds is left out: text, list markers and notes, which are not counted either,
//!   and the rows of the tables in it.
//! - The tables in a note, a header or a footer are its own, and those of the text around a note go on
//!   after it.
//! - The cell above is the one with the same edges, or with edges at most 3 twips from them
//!   ([`super::super::cells`]): `\cellx` is a cell's right edge, and the edge of the cell before it, or the
//!   row's `\trleft`, is its left one. A cell that continues no set keeps its contents, and the cells after
//!   it can continue the set that it starts.
//! - `\cldel` says that a cell is deleted: "the table cell technically no longer exists in the document". It
//!   is left out with what it holds, and a row that has only such cells ends no paragraph, unless text
//!   comes between them and its end. Neither such a
//!   cell nor one whose mark is deleted (`\deleted`) starts a set: the cell after it starts the rest of a
//!   set merged across.
//! - A row's definitions (`\trowd` and the words after it) can come before its cells, after them, or both,
//!   and a row without any has those of the row before it. The ones at the row's end count, so a file with
//!   merged cells is read twice: first for which of its cells are covered ([`Scan`]).
//! - A nested table's cells end with `\nestcell`, and its rows with `\nestrow`, which is in the group with
//!   the row's definitions (`\*\nesttableprops`). `\itap` is how deep a paragraph is in tables. A table
//!   ends at a paragraph that is less deep, and a nested one also with the cell it is in.
//! - A nested row can end in the text, outside of that group. The definitions in the text may be its own
//!   then, so they don't count for the row around it.
//! - When definitions come again in the text of a row, other than its first ones, and a cell or a row of a
//!   nested table ends next, whose they are isn't known. The nested row merges cells only by definitions in
//!   its group, and the row around it only by ones that come after its last nested cell.
//! - A nested cell whose paragraph has no `\itap` is one of a table that is two deep. When a row that is
//!   deeper ends with too few cells after it, the cell can be one of that row, and the next row that is two
//!   deep merges none.
//! - A row must have as many cells as definitions, and one that hasn't merges no cells. It keeps the text of
//!   its deleted cells too, with a warning when the row places any text, note or cell.
//! - A row that the file doesn't end merges no cells. Neither do the cells of a row past [`MAX_CELLS`] and
//!   of tables nested deeper than [`MAX_NESTED`]: their text is placed.

use super::super::cells::{Contents, Merge, RowCell, Sets};
use super::{Chars, Dest, Group, Reader};

/// The most cells of a row whose definitions are read.
const MAX_CELLS: usize = 1024;
/// The deepest nesting of tables whose cells are merged.
const MAX_NESTED: usize = 64;

/// What the text up to the end of a paragraph, a cell or a row, from the end before it, is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Text {
    /// Text that is placed.
    #[default]
    Placed,
    /// The last text of a cell that the one above it covers: it is left out, and the cell is blank.
    Blank,
    /// Other text of a covered cell: it is left out, and no cell or row ends with it.
    LeftOut,
    /// The last text of a cell whose definition says that it is deleted: it is left out, and no cell ends
    /// with it, also not one before it whose mark is hidden.
    Deleted,
    /// The text after the last cell of a row of such cells: it is placed, and without any the row ends no
    /// paragraph.
    DeletedRow,
}

/// A cell's definition.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cell {
    /// Its right edge, in twips.
    right: i32,
    across: Merge,
    down: Merge,
    /// It is deleted (`\cldel`).
    deleted: bool,
}

/// A cell of the row being read that has ended.
struct Ended {
    /// The first and the last of [`Scan::texts`] in it.
    texts: (usize, usize),
    /// Its mark is deleted.
    deleted: bool,
}

/// The definitions of a table's rows: [`Table::cells`], [`Table::defined`] and [`Table::left`].
type Definitions = (Vec<Cell>, usize, i32);

/// A covered or deleted cell: the first and the last of [`Scan::texts`] in it, and what the last one is.
type CoveredCell = ((usize, usize), Text);

/// The table being read at one depth.
#[derive(Default)]
pub(super) struct Table {
    /// A `\trowd` has come since the last row's end.
    begun: bool,
    /// The definitions of its rows' cells, until the next `\trowd`.
    cells: Vec<Cell>,
    /// How many definitions its rows have, with those past [`MAX_CELLS`].
    defined: usize,
    /// The definition that the next `\cellx` ends.
    cell: Cell,
    /// The left edge of its rows (`\trleft`).
    left: i32,
    /// The row's definitions before a `\trowd` that came again in it, until the next cell or row ends.
    before: Option<Definitions>,
    /// The row has had definitions that can be those of a row nested in it.
    unclear: bool,
    /// A cell without `\itap` has ended since the last row of a nested table.
    loose: bool,
    /// Some of the row's cells can be those of a row nested in it.
    unsure: bool,
    /// The cells of the row that have ended.
    ended: Vec<Ended>,
    /// The first of [`Scan::texts`] in the cell being read.
    start: usize,
    /// How many cells of the row have ended, with those past [`MAX_CELLS`].
    count: usize,
    /// The sets that the last row's cells are in with the cells above or below them.
    sets: Sets,
}

/// Finds the covered cells of a file. Nothing is placed meanwhile.
#[derive(Default)]
struct Scan {
    /// The text up to each end of a paragraph, a cell or a row in the file.
    texts: Vec<Text>,
    /// The tables around the text being read, the outermost one first.
    tables: Vec<Table>,
    /// The rows that keep the text of a deleted cell ([`Table::keeps_deleted`]), in the order of their ends:
    /// the first and the last of `texts` in each. Only the second reading tells whether they place anything.
    kept_rows: Vec<(usize, usize)>,
}

impl Scan {
    /// The table at `depth`, from 1. None: it is nested too deep.
    fn table(&mut self, depth: usize) -> Option<&mut Table> {
        if depth > MAX_NESTED {
            return None;
        }
        while self.tables.len() < depth {
            self.tables.push(Table { start: self.texts.len(), ..Table::default() });
        }
        self.tables.get_mut(depth.checked_sub(1)?)
    }

    /// A cell or a row of the table at `depth` ends. Definitions that came again in the text before it are
    /// those of the outermost row, unless the cell or row is nested: then they can be those of either.
    fn settle_definitions(&mut self, depth: usize) {
        let Some(outer) = self.tables.first_mut() else { return };
        let Some((cells, defined, left)) = outer.before.take().filter(|_| depth > 1) else { return };
        outer.unclear |= (&cells, defined, left) != (&outer.cells, outer.defined, outer.left);
        if outer.unclear {
            outer.cells.clear();
            outer.defined = 0;
        }
        // The nested row doesn't have the definitions of the one before it when these can be its own.
        if let Some(table) = self.table(depth)
            && !table.begun
        {
            table.cells.clear();
            table.defined = 0;
        }
    }

    /// A cell of the table at `depth` ends; `deleted`: its mark is deleted.
    fn end_cell(&mut self, depth: usize, deleted: bool) {
        self.tables.truncate(depth);
        self.settle_definitions(depth);
        let end = self.texts.len();
        if let Some(table) = self.table(depth) {
            let start = std::mem::replace(&mut table.start, end + 1);
            table.count += 1;
            // Only a cell with a definition can be covered.
            if table.ended.len() < MAX_CELLS {
                table.ended.push(Ended { texts: (start, end), deleted });
            }
        }
        self.texts.push(Text::Placed);
    }

    /// A row of the table at `depth` ends.
    fn end_row(&mut self, depth: usize) {
        self.tables.truncate(depth);
        self.settle_definitions(depth);
        if depth > 1 {
            let whole = self.tables.get(depth - 1).is_some_and(|table| table.count > 0 && table.count == table.defined);
            if let Some(table) = self.tables.get_mut(1) {
                table.unsure |= std::mem::take(&mut table.loose) && depth > 2 && !whole;
            }
        }
        let next = self.texts.len() + 1;
        let covered = self.table(depth).map(|table| {
            let start = table.ended.first().map_or(table.start, |cell| cell.texts.0);
            (table.start, table.begun, table.unclear) = (next, false, false);
            (table.keeps_deleted().then_some(start), table.merge())
        });
        let (kept, (covered, row)) = covered.unwrap_or_default();
        if let Some(start) = kept {
            self.kept_rows.push((start, self.texts.len()));
        }
        for ((start, end), text) in covered {
            if let Some(cell) = self.texts.get_mut(start..=end) {
                cell.fill(Text::LeftOut);
            }
            if let Some(last) = self.texts.get_mut(end) {
                *last = text;
            }
        }
        self.texts.push(row);
    }

    /// A paragraph that is `depth` deep in tables ends.
    fn end_paragraph(&mut self, depth: usize) {
        // A row's paragraphs should say how deep they are, but some may not: no table ends in its row.
        let in_rows = self.tables.iter().rposition(|table| table.begun || !table.ended.is_empty()).map_or(0, |at| at + 1);
        self.tables.truncate(depth.max(in_rows));
        // The first cell of a table starts with this paragraph, and not with the ones before the table.
        self.table(depth);
        self.texts.push(Text::Placed);
    }
}

impl Table {
    /// Which definition each cell of the row has isn't known, as their numbers differ or some of the cells
    /// can be those of a row nested in it.
    fn unmatched(&self) -> bool {
        self.unsure || self.count != self.defined
    }

    /// Does the row that ends define a deleted cell whose text stays, since which of its cells that is isn't
    /// known?
    fn keeps_deleted(&self) -> bool {
        self.unmatched() && self.cells.iter().any(|cell| cell.deleted)
    }

    /// Ends the row: the texts of the ones of its cells that are covered or deleted, with what the last text
    /// of each is, and what the row's end is.
    fn merge(&mut self) -> (Vec<CoveredCell>, Text) {
        let unmatched = self.unmatched();
        let (ended, count) = (std::mem::take(&mut self.ended), std::mem::take(&mut self.count));
        self.unsure = false;
        if ended.is_empty() {
            return Default::default();
        }
        if unmatched {
            self.sets = Sets::default();
            return Default::default();
        }
        let mut right = self.left;
        let cells: Vec<RowCell> = ended
            .iter()
            .zip(&self.cells)
            .map(|(ended, cell)| {
                let left = right;
                right = cell.right.max(left);
                RowCell { edges: (left, right), across: cell.across, down: cell.down, deleted: ended.deleted || cell.deleted }
            })
            .collect();
        let mut covered = vec![];
        for ((ended, cell), contents) in ended.iter().zip(&self.cells).zip(self.sets.end_row(&cells)) {
            let text = match contents {
                _ if cell.deleted => Text::Deleted,
                Contents::Placed => continue,
                Contents::Blank => Text::Blank,
                Contents::Across => Text::LeftOut,
            };
            covered.push((ended.texts, text));
        }
        let deleted = count == cells.len() && self.cells.iter().all(|cell| cell.deleted);
        (covered, if deleted { Text::DeletedRow } else { Text::Placed })
    }
}

/// Which cells of the file are covered, and how far it has been read.
#[derive(Default)]
pub(super) struct Cells {
    /// The first reading.
    scan: Option<Scan>,
    /// What it found.
    texts: Vec<Text>,
    /// The one of `texts` being read.
    at: usize,
    /// How many cells and rows have ended.
    pub(super) ended: usize,
    /// Deleted cells were placed in the text being read, apart from its notes: a row whose cells don't match its
    /// definitions placed text, a note or a cell.
    pub(super) kept_deleted: bool,
    /// The same in a note that has ended and has text.
    pub(super) kept_in_notes: bool,
    /// [`Scan::kept_rows`].
    kept_rows: Vec<(usize, usize)>,
}

/// What is around a note and goes on after it.
pub(super) struct Around {
    tables: Vec<Table>,
    /// [`Cells::kept_deleted`] before the note.
    kept_deleted: bool,
}

impl Cells {
    /// For the first reading, which finds the covered cells and places nothing.
    fn first_reading() -> Self {
        Self { scan: Some(Scan::default()), ..Self::default() }
    }

    /// For the second reading, with what the first one found.
    fn second_reading(self) -> Self {
        let Scan { texts, kept_rows, .. } = self.scan.unwrap_or_default();
        Self { texts, kept_rows, ..Self::default() }
    }

    /// A note starts. Gives what is around it; the note has no tables and no deleted cells yet.
    pub(super) fn start_note(&mut self) -> Around {
        Around {
            tables: self.scan.as_mut().map(|scan| std::mem::take(&mut scan.tables)).unwrap_or_default(),
            kept_deleted: std::mem::take(&mut self.kept_deleted),
        }
    }

    /// The note has ended, and what is `around` it goes on. The deleted cells of a note that is `blank`, which
    /// is left out, are not placed.
    pub(super) fn end_note(&mut self, around: Around, blank: bool) {
        if let Some(scan) = &mut self.scan {
            scan.tables = around.tables;
        }
        self.kept_in_notes |= self.kept_deleted && !blank;
        self.kept_deleted = around.kept_deleted;
    }

    /// What the text being read is.
    fn text(&self) -> Text {
        if self.scan.is_some() {
            return Text::LeftOut;
        }
        self.texts.get(self.at).copied().unwrap_or_default()
    }

    /// A cell or a row ends.
    fn end(&mut self) {
        self.at += 1;
        self.ended += 1;
    }
}

/// May the RTF text `bytes` have a covered or a deleted cell?
fn has_covered_cells(bytes: &[u8]) -> bool {
    let has = |word: &[u8]| bytes.windows(word.len()).any(|w| w == word);
    has(b"\\clmrg") || has(b"\\clvmrg") || has(b"\\cldel")
}

/// The covered cells of the RTF text `bytes`, for the second reading of it by a reader that starts as
/// `reader` gives it. The words that say which cells are covered can come after the cells.
pub(super) fn covered_cells(bytes: &[u8], reader: impl FnOnce() -> Reader) -> Cells {
    if !has_covered_cells(bytes) {
        return Cells::default();
    }
    let mut first = Reader { cells: Cells::first_reading(), ..reader() };
    first.read(bytes);
    first.cells.second_reading()
}

impl Reader {
    /// Is the text being read that of a covered or a deleted cell, which is left out?
    pub(super) fn covered(&self) -> bool {
        !matches!(self.cells.text(), Text::Placed | Text::DeletedRow)
    }

    /// Does the row being read, which ends, have only deleted cells and no text after them?
    fn no_row(&self) -> bool {
        let text = self.flow.cell_text || self.flow.cell_note.is_some();
        self.cells.text() == Text::DeletedRow && !text
    }

    /// How deep the paragraph being read is in tables.
    pub(super) fn table_depth(&self) -> usize {
        let para = &self.group.para;
        if para.table { usize::try_from(para.itap).unwrap_or(0).max(1) } else { 0 }
    }

    /// Text, a note or a cell that is `depth` deep in tables is placed.
    pub(super) fn place_content(&mut self, depth: usize) {
        self.flow.content = Some(depth);
        let depth = depth.min(MAX_NESTED);
        while self.flow.placed.pop_if(|(_, before)| *before <= depth).is_some() {}
        self.flow.placed.push((self.cells.at, depth));
    }

    /// Does the row at `depth` that ends keep the text of a deleted cell, and has it placed anything? What is
    /// less deep than a nested row is in the cell around it.
    fn places_deleted(&self, depth: usize) -> bool {
        let rows = &self.cells.kept_rows;
        let row = rows.binary_search_by_key(&self.cells.at, |(_, end)| *end).ok().and_then(|i| rows.get(i));
        let Some(&(start, _)) = row.filter(|_| !self.covered()) else { return false };
        // The paragraphs of a row that isn't nested may not say that they are in a table.
        let least = if depth > 1 { depth } else { 0 };
        self.flow.placed.iter().rev().find(|(_, depth)| *depth >= least).is_some_and(|(at, _)| *at >= start)
    }

    /// Reads control word `w` of a row's definitions, or the end of a cell or a row. False: it is read
    /// like any other.
    pub(super) fn table_word(&mut self, w: &str, n: Option<i32>, starred: bool) -> bool {
        let depth = match self.group.dest {
            Dest::Body if w == "nesttableprops" => {
                self.set_dest(Dest::NestedRow);
                return true;
            }
            _ if starred => return false,
            // A row that is not nested has its definitions in the text.
            Dest::Body => 1,
            Dest::NestedRow => self.table_depth().max(2),
            Dest::Fonts | Dest::Colors | Dest::List(_) | Dest::Skip => return false,
        };
        let in_text = self.group.dest == Dest::Body;
        match w {
            "cell" | "nestcell" if in_text => {
                self.end_table_cell(w == "nestcell");
                return true;
            }
            "row" if in_text => {
                self.end_table_row(w);
                return true;
            }
            "nestrow" => {
                self.end_table_row(w);
                return true;
            }
            _ => {}
        }
        let Some(scan) = &mut self.cells.scan else { return false };
        if !matches!(w, "trowd" | "trleft" | "tcelld" | "clmgf" | "clmrg" | "clvmgf" | "clvmrg" | "cldel" | "cellx") {
            return false;
        }
        let Some(table) = scan.table(depth) else { return true };
        let v = n.unwrap_or(0);
        match w {
            "trowd" => {
                let cells = std::mem::take(&mut table.cells);
                if in_text && table.begun && table.before.is_none() && (table.defined > 0 || table.unclear) {
                    table.before = Some((cells, table.defined, table.left));
                }
                (table.begun, table.defined, table.cell, table.left) = (true, 0, Cell::default(), 0);
            }
            "trleft" => table.left = v,
            "tcelld" => table.cell = Cell::default(),
            "cldel" => table.cell.deleted = true,
            "clmgf" => table.cell.across = Merge::First,
            "clvmgf" => table.cell.down = Merge::First,
            "clmrg" if table.cell.across == Merge::No => table.cell.across = Merge::Next,
            "clvmrg" if table.cell.down == Merge::No => table.cell.down = Merge::Next,
            "cellx" => {
                let cell = std::mem::take(&mut table.cell);
                table.defined += 1;
                if table.cells.len() < MAX_CELLS {
                    table.cells.push(Cell { right: v, ..cell });
                }
            }
            _ => {}
        }
        true
    }

    /// Ends the cell being read at `\cell`, or at `\nestcell` (`nested`). A hidden or deleted mark ends no
    /// cell of the text, but it has a definition.
    pub(super) fn end_table_cell(&mut self, nested: bool) {
        self.finish_bytes();
        let Group { para, chars, .. } = self.group;
        let hidden = self.left_out();
        let depth = if nested { self.table_depth().max(2) } else { 1 };
        // A nested cell without `\itap` can be one of a row at any depth.
        let loose = nested && self.table_depth() < 2;
        let tab_depth = if loose { usize::MAX } else { depth };
        match self.cells.text() {
            Text::Placed => {
                self.flow.hidden_end = hidden.then_some(depth);
                // Hidden characters don't format the cell: the text before its hidden mark does. The
                // paragraph of that text has the formatting at its mark, as in `join_line`.
                let format = if !hidden {
                    Some(chars)
                } else if self.flow.cell_text {
                    self.flow.spans.last().map(|(_, c)| *c)
                } else {
                    self.flow.cell_note
                };
                if !hidden {
                    self.end_cell_line();
                    self.cell_tab();
                    (self.flow.cell_tab, self.flow.cell_depth) = (true, tab_depth);
                }
                // The text before the mark of a nested cell is in that cell, also without `\itap`.
                if !hidden || self.flow.content >= Some(self.table_depth()) {
                    self.place_content(depth);
                }
                if let Some(format) = format {
                    // No line is drawn along the tab to a blank cell.
                    self.flow.cell_end = (para, Chars { underline: false, strike: false, ..format });
                }
            }
            Text::Deleted => self.revisions = true,
            Text::Blank if hidden => self.flow.hidden_end = Some(depth),
            // A cell merged into the one to its left ends that one when the mark of that one is hidden.
            text if text == Text::Blank || (!hidden && self.flow.hidden_end == Some(depth)) => {
                self.flow.hidden_end = None;
                // The tab, and the end of the text of a cell with a hidden mark, are not formatted as the
                // text that is left out.
                (self.group.para, self.group.chars) = self.flow.cell_end;
                if self.flow.line.begun {
                    self.end_cell_line();
                } else {
                    // The marker of a cell without visible text isn't that of the next one.
                    self.flow.drawn.clear();
                }
                self.cell_tab();
                (self.flow.cell_tab, self.flow.cell_depth) = (true, tab_depth);
                (self.group.para, self.group.chars) = (para, chars);
                self.place_content(depth);
            }
            _ => {}
        }
        (self.flow.cell_text, self.flow.cell_note, self.flow.content) = (false, None, None);
        // The text after a hidden mark can go on in the formatting of the text before it.
        self.flow.covered_end = self.covered().then_some((para, Chars { hidden: false, ..chars }));
        match &mut self.cells.scan {
            Some(scan) => {
                scan.end_cell(depth, self.group.deleted);
                if loose && let Some(table) = scan.tables.get_mut(1) {
                    table.loose = true;
                }
            }
            None => self.cells.end(),
        }
    }

    /// Ends the row being read at control word `w`: `\row`, or `\nestrow`, which can be in the group with
    /// the row's definitions.
    pub(super) fn end_table_row(&mut self, w: &str) {
        self.finish_bytes();
        let depth = if w == "nestrow" { self.table_depth().max(2) } else { 1 };
        self.cells.kept_deleted |= self.places_deleted(depth);
        if self.no_row() {
            if !self.flow.line.begun {
                self.flow.drawn.clear();
            }
        } else if !self.covered() {
            let group = self.group;
            self.group.dest = Dest::Body;
            // A row that ends in the formatting of a covered cell takes that of the cell before it, but text
            // or a note between that cell and the row's end has its own.
            let own = self.flow.cell_text || self.flow.cell_note.is_some();
            if let Some((para, chars)) = self.flow.covered_end.take().filter(|_| !own) {
                let last = Some(self.cells.ended);
                if para == group.para && group.pard != last {
                    self.group.para = self.flow.cell_end.0;
                }
                if chars == group.chars && group.plain != last {
                    self.group.chars = self.flow.cell_end.1;
                }
            }
            // The tab after a cell of the row around a nested one isn't that of the nested row's last cell.
            if self.flow.cell_depth < depth && !self.left_out() {
                self.cell_tab();
            }
            self.end_paragraph(w);
            self.group = group;
            (self.flow.cell_text, self.flow.cell_note, self.flow.content, self.flow.hidden_end) = (false, None, None, None);
        }
        // The last definitions in the text may be those of a nested row that ends in the text.
        let unclear = depth > 1 && self.group.dest == Dest::Body;
        match &mut self.cells.scan {
            Some(scan) => {
                scan.end_row(depth);
                if unclear && let Some(table) = scan.tables.first_mut() {
                    table.cells.clear();
                    table.defined = 0;
                }
            }
            None => self.cells.end(),
        }
    }

    /// Ends a paragraph of the text, which can end the tables before it.
    pub(super) fn end_tables(&mut self) {
        let depth = self.table_depth();
        match &mut self.cells.scan {
            Some(scan) => scan.end_paragraph(depth),
            None => self.cells.at += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Justify, MAX_PARAGRAPHS, import};
    use super::*;
    use crate::text::Story;

    fn read(body: &str) -> Story {
        import(format!(r"{{\rtf1\ansi {body}}}").as_bytes(), "file.place").unwrap().0
    }

    fn text(body: &str) -> String {
        read(body).runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// The definitions of a row: the words of each cell and its right edge.
    fn defs(cells: &[(&str, i32)]) -> String {
        cells.iter().fold(r"\trowd".to_string(), |s, (words, right)| s + words + &format!(r"\cellx{right}"))
    }

    /// The cells of a row, each a paragraph.
    fn cells(texts: &[&str]) -> String {
        texts.iter().fold(r"\pard\intbl ".to_string(), |s, t| s + t + r"\cell ")
    }

    /// A row with its definitions before its cells.
    fn row(definitions: &[(&str, i32)], texts: &[&str]) -> String {
        defs(definitions) + &cells(texts) + r"\row "
    }

    /// A row of a nested table at `depth`, with its definitions after its cells.
    fn nested(depth: usize, definitions: &[(&str, i32)], texts: &[&str]) -> String {
        let cells = texts.iter().fold(format!(r"\pard\intbl\itap{depth} "), |s, t| s + t + r"\nestcell{\nonesttables\par}");
        format!(r"{cells}{{\*\nesttableprops{}\nestrow}}{{\nonesttables\par}}", defs(definitions))
    }

    const A: &str = r"\clmgf";
    const ACROSS: &str = r"\clmrg";
    const D: &str = r"\clvmgf";
    const DOWN: &str = r"\clvmrg";

    #[test]
    fn a_cell_merged_into_the_one_to_its_left_adds_no_tab() {
        let three = row(&[(A, 100), (ACROSS, 200), (ACROSS, 300), ("", 400)], &["a", "x", "y", "b"]);
        assert_eq!(text(&three), "a\tb");
        // The first cell is blank, and so is the set's last one.
        let blank = row(&[(A, 100), (ACROSS, 200), ("", 300)], &["", "x", "b"]);
        assert_eq!(text(&blank), "\tb");
        let sets = row(&[(A, 100), (ACROSS, 200), (A, 300), (ACROSS, 400)], &["a", "x", "b", "y"]);
        assert_eq!(text(&sets), "a\tb");
    }

    #[test]
    fn a_cell_merged_into_the_one_above_it_is_blank() {
        let table = [
            row(&[(D, 100), ("", 200)], &["a", "b"]),
            row(&[(DOWN, 100), ("", 200)], &["x", "c"]),
            row(&[(DOWN, 100), ("", 200)], &["y", "d"]),
            row(&[("", 100), ("", 200)], &["e", "f"]),
        ];
        assert_eq!(text(&table.concat()), "a\tb\n\tc\n\td\ne\tf");
        let last = row(&[("", 100), (D, 200), ("", 300)], &["a", "b", "c"]) + &row(&[("", 100), (DOWN, 200), ("", 300)], &["d", "x", "e"]);
        assert_eq!(text(&last), "a\tb\tc\nd\t\te");
    }

    #[test]
    fn cells_merged_across_and_down_have_the_first_ones_text() {
        let table = [
            row(&[(r"\clmgf\clvmgf", 100), (r"\clmrg\clvmgf", 200), ("", 300)], &["a", "x", "b"]),
            row(&[(r"\clmgf\clvmrg", 100), (r"\clmrg\clvmrg", 200), ("", 300)], &["y", "z", "c"]),
        ];
        assert_eq!(text(&table.concat()), "a\tb\n\tc");
        // One wide cell continues the set of two merged ones.
        let wide = [row(&[(r"\clmgf\clvmgf", 100), (ACROSS, 200), ("", 300)], &["a", "x", "b"]), row(&[(DOWN, 200), ("", 300)], &["y", "c"])];
        assert_eq!(text(&wide.concat()), "a\tb\n\tc");
    }

    #[test]
    fn a_merged_cell_without_a_first_one_keeps_its_text() {
        let across = row(&[("", 100), (ACROSS, 200), (ACROSS, 300)], &["a", "b", "x"]);
        assert_eq!(text(&across), "a\tb", "the second cell starts the set that the third one continues");
        assert_eq!(text(&row(&[(ACROSS, 100), ("", 200)], &["a", "b"])), "a\tb");
        let down = [row(&[(DOWN, 100), ("", 200)], &["a", "b"]), row(&[(DOWN, 100), ("", 200)], &["x", "c"])];
        assert_eq!(text(&down.concat()), "a\tb\n\tc");
        // A cell in no set ends the one above it.
        let ended =
            [row(&[(D, 100), ("", 200)], &["a", "b"]), row(&[("", 100), ("", 200)], &["c", "d"]), row(&[(DOWN, 100), ("", 200)], &["e", "f"])];
        assert_eq!(text(&ended.concat()), "a\tb\nc\td\ne\tf");
        // A cell with both words is a first one.
        let first = [row(&[(D, 100), ("", 200)], &["a", "b"]), row(&[(r"\clvmrg\clvmgf", 100), (r"\clmrg\clmgf", 200)], &["c", "d"])];
        assert_eq!(text(&first.concat()), "a\tb\nc\td");
    }

    #[test]
    fn a_cell_continues_the_set_with_its_own_edges() {
        let first = row(&[("", 100), (D, 200), ("", 300)], &["a", "b", "c"]);
        // The second cell of a row with fewer cells isn't below the second one of the row above.
        assert_eq!(text(&[first.as_str(), &row(&[("", 200), (DOWN, 300)], &["d", "e"])].concat()), "a\tb\tc\nd\te");
        // A row that starts further right.
        let later = |words: &str| format!(r"\trowd\trleft100{words}\cellx200\cellx300") + &cells(&["x", "d"]) + r"\row ";
        assert_eq!(text(&[first.as_str(), &later(DOWN)].concat()), "a\tb\tc\n\td");
        let wider = row(&[(DOWN, 200), ("", 300)], &["d", "e"]);
        assert_eq!(text(&[first.as_str(), &wider].concat()), "a\tb\tc\nd\te");
        // Edges that go back.
        let back = row(&[(DOWN, 200), (DOWN, 100), ("", 300)], &["d", "e", "f"]);
        assert_eq!(text(&[first.as_str(), &back].concat()), "a\tb\tc\nd\te\tf");
    }

    #[test]
    fn the_definitions_at_the_end_of_a_row_count() {
        let merged = [(A, 100), (ACROSS, 200), ("", 300)];
        let plain = [("", 100), ("", 200), ("", 300)];
        let texts = cells(&["a", "b", "c"]);
        assert_eq!(text(&(texts.clone() + &defs(&merged) + r"\row ")), "a\tc", "only after the cells");
        assert_eq!(text(&(defs(&merged) + &texts + &defs(&merged) + r"\row ")), "a\tc", "before and after");
        assert_eq!(text(&(defs(&plain) + &texts + &defs(&merged) + r"\row ")), "a\tc");
        assert_eq!(text(&(defs(&merged) + &texts + &defs(&plain) + r"\row ")), "a\tb\tc");
        // A row without definitions has those of the row before it.
        assert_eq!(text(&(row(&merged, &["a", "x", "c"]) + &cells(&["d", "y", "f"]) + r"\row ")), "a\tc\nd\tf");
        // `\tcelld` sets the defaults of a cell.
        assert_eq!(text(&row(&[(A, 100), (r"\clmrg\tcelld", 200)], &["a", "b"])), "a\tb");
        assert_eq!(text(&(defs(&merged) + &texts)), "a\tb\tc", "a row that the file doesn't end");
    }

    #[test]
    fn a_row_with_more_or_fewer_cells_than_definitions_merges_none() {
        assert_eq!(text(&row(&[(A, 100), (ACROSS, 200)], &["a", "b", "c"])), "a\tb\tc");
        assert_eq!(text(&row(&[(A, 100), (ACROSS, 200), (ACROSS, 300)], &["a", "b"])), "a\tb");
        // The cells of a row that has no end are before those of the next one.
        let unended = r"\trowd\cellx100\cellx200\pard\intbl a\cell b\cell\pard and\par ";
        assert_eq!(text(&[unended, &row(&[(A, 100), (ACROSS, 200)], &["c", "d"])].concat()), "a\tb\tand\nc\td");
        let none = row(&[(D, 100), ("", 200)], &["a", "b"]) + r"\trowd\row " + &row(&[(DOWN, 100), ("", 200)], &["x", "c"]);
        assert_eq!(text(&none), "a\tb\n\n\tc", "a row without cells ends no set");
    }

    #[test]
    fn a_table_after_other_text_continues_no_set() {
        let (first, second) = (row(&[(D, 100), ("", 200)], &["a", "b"]), row(&[(DOWN, 100), ("", 200)], &["c", "d"]));
        for between in [r"\pard and\par ", r"\pard\itap0 and\par ", r"\pard and\sect "] {
            assert_eq!(text(&[first.as_str(), between, &second].concat()), "a\tb\nand\nc\td", "{between}");
        }
        assert_eq!(text(&[first.as_str(), r"\pard{\v and\par}", &second].concat()), "a\tb\nc\td", "a hidden paragraph");
        // A paragraph in a cell ends no table, also without `\intbl` after the row's first cell.
        let long = r"\trowd\clvmrg\cellx100\cellx200\pard\intbl x\par y\cell\pard c\par d\cell\row ";
        assert_eq!(text(&[first.as_str(), long].concat()), "a\tb\n\tc\nd");
        assert_eq!(text(r"\trowd\clmgf\cellx100\clmrg\cellx200\pard a\par b\cell x\cell\row after"), "a\nb\nafter");
    }

    #[test]
    fn the_tables_in_a_cell_merge_their_own_cells() {
        let inner = [nested(2, &[(A, 50), (ACROSS, 70), (D, 90)], &["a", "x", "b"]), nested(2, &[("", 70), (DOWN, 90)], &["c", "y"])];
        let outer = |first: &str| defs(&[("", 100), ("", 200)]) + first + r"\pard\intbl after\cell z\cell\row ";
        assert_eq!(text(&outer(&inner.concat())), "a\tb\nc\t\nafter\tz");
        // A nested table's rows end without merged cells too.
        let plain = [nested(2, &[("", 50), ("", 90)], &["a", "b"]), nested(2, &[("", 50), ("", 90)], &["c", "d"])];
        assert_eq!(text(&outer(&plain.concat())), "a\tb\nc\td\nafter\tz");
        // The definitions of the row around it, which come again after the nested table, stay its own.
        let around = defs(&[(D, 100), ("", 200)])
            + &nested(2, &[(D, 90)], &["a"])
            + &defs(&[(D, 100), ("", 200)])
            + &nested(2, &[(DOWN, 90)], &["x"])
            + r"\pard\intbl b\cell c\cell\row "
            + &row(&[(DOWN, 100), ("", 200)], &["y", "d"]);
        assert_eq!(text(&around), "a\n\nb\tc\n\td");
        // The table in the next cell, or after other text in the cell, is another one.
        let first = nested(2, &[(D, 90)], &["a"]);
        let second = nested(2, &[(DOWN, 90)], &["b"]);
        let next = defs(&[("", 100), ("", 200)]) + &first + r"\pard\intbl c\cell " + &second + r"\pard\intbl d\cell\row ";
        assert_eq!(text(&next), "a\nc\tb\nd");
        let after = defs(&[("", 100)]) + &first + r"\pard\intbl c\par " + &second + r"\pard\intbl d\cell\row ";
        assert_eq!(text(&after), "a\nc\nb\nd");
    }

    #[test]
    fn nested_rows_that_are_written_otherwise_hide_no_other_text() {
        // The definitions of a nested row in the text, where those of the row around it are.
        let inner = r"\pard\intbl\itap2\trowd\clmgf\cellx50\clmrg\cellx90 a\nestcell x\nestcell\nestrow";
        let around = |again: &str| defs(&[("", 100), ("", 200)]) + inner + again + r"\pard\intbl b\cell c\cell\row ";
        assert_eq!(text(&around("")), "a\tx\nb\tc");
        assert_eq!(text(&around(&defs(&[(A, 100), (ACROSS, 200)]))), "a\tx\nb");
        // A paragraph that doesn't say that it is in the nested table.
        let table = nested(2, &[(A, 100), (ACROSS, 200), ("", 300)], &["a", r"x\par\pard\intbl y", "b"]);
        assert_eq!(text(&(table + r"\pard after")), "a\tb\nafter");
    }

    #[test]
    fn definitions_that_can_be_those_of_a_nested_row_hide_no_text() {
        let (merged, plain) = ([(A, 50), (ACROSS, 90)], [("", 50), ("", 90)]);
        // The row's definitions are in the text before its cells, and in its group in `own`.
        let inner = |before: &str, own: &str| {
            let cells = r"\pard\intbl\itap2 y\nestcell z\nestcell";
            format!(r"{before}{cells}{{\*\nesttableprops{own}\nestrow}}")
        };
        // The row around the nested one merges cells when its definitions come again after it.
        let covering = defs(&[(A, 100), (ACROSS, 200)]);
        let covered = [covering.as_str(), r"\pard\intbl a\cell ", &inner(&defs(&plain), &defs(&plain)), r"\pard\intbl x\cell"].concat();
        assert_eq!(text(&format!(r"{covered}\row\pard b")), "a\ty\tz\nx\nb");
        assert_eq!(text(&format!(r"{covered}{covering}\row\pard b")), "a\nb");
        // The merged cells of the nested row cover none of the row around it.
        let around = |inner: &str| defs(&[("", 100), ("", 200)]) + inner + r"\pard\intbl b\cell c\cell\row ";
        assert_eq!(text(&around(&inner(&defs(&merged), &defs(&merged)))), "y\nb\tc");
        assert_eq!(text(&around(&inner(&defs(&merged), ""))), "y\tz\nb\tc", "definitions only in the text");
        // The row doesn't have the definitions of the nested row before it either.
        let two = nested(2, &merged, &["p", "q"]) + &inner(&defs(&plain), "");
        assert_eq!(text(&around(&two)), "p\ny\tz\nb\tc");
        // Definitions between the nested cells and the end of their row.
        let after = r"\pard\intbl\itap2 y\nestcell z\nestcell".to_string() + &defs(&merged) + r"{\*\nesttableprops\nestrow}";
        assert_eq!(text(&around(&after)), "y\tz\nb\tc");
        // Two nested rows with the same definitions, and the ones of a row that was given up.
        let twice = inner(&defs(&merged), "").repeat(2);
        assert_eq!(text(&around(&twice)), "y\tz\ny\tz\nb\tc");
        let given_up = covering.clone() + r"\pard and\par " + &around(&nested(2, &[("", 90)], &["z"]));
        assert_eq!(text(&given_up), "and\nz\nb\tc");
        // A nested row that ends in the text, with its definitions on both sides of its cells, after a row.
        let both = format!(r"\pard\intbl\itap2{0} y\nestcell z\nestcell{0}\nestrow\pard\intbl d\cell e\cell\row ", defs(&merged));
        assert_eq!(text(&(row(&[("", 100), ("", 200)], &["a", "b"]) + &both)), "a\tb\ny\tz\nd\te");
        // A `\trowd` without definitions before the row's own.
        let empty = [r"\trowd", &covering, &nested(2, &[("", 90)], &["z"]), r"\pard\intbl b\cell c\cell\row\pard d"].concat();
        assert_eq!(text(&empty), "z\nb\nd");
    }

    #[test]
    fn cells_that_can_be_those_of_a_deeper_row_are_kept() {
        // The first three cells are those of the deeper row, and only the first one says how deep it is.
        let deep = r"\pard\intbl\itap3 p\nestcell\pard\intbl x\nestcell\pard\intbl q\nestcell\pard\intbl\itap3";
        let deep = deep.to_string() + r"{\*\nesttableprops\trowd\cellx30\cellx60\cellx90\nestrow}";
        let table = deep + &nested(2, &[(A, 100), (ACROSS, 200), ("", 300)], &["r"]);
        assert_eq!(text(&(table + r"\pard after")), "p\tx\tq\nr\nafter");
        // A deeper row that has all of its cells takes none of those before it.
        let held = r"\pard\intbl a\nestcell".to_string() + &nested(3, &[("", 50), ("", 90)], &["p", "q"]);
        let table = held + r"\pard\intbl x\nestcell{\*\nesttableprops\trowd\clmgf\cellx100\clmrg\cellx200\nestrow}";
        assert_eq!(text(&(table + r"\pard after")), "a\nafter");
    }

    #[test]
    fn what_a_covered_cell_holds_is_left_out() {
        for held in [
            r"x\par y\line z\tab\emdash\~\u233?\'e9",
            r"x{\pict\pngblip 89504e47}y",
            r"{\field{\*\fldinst HYPERLINK x}{\fldrslt link}}",
            r"{\listtext 1.\tab}x\par{\listtext 2.\tab}",
            r"{\footnote note}{\b\fs96 x\par}",
        ] {
            let table = [row(&[(D, 100), ("", 200)], &["a", "b"]), row(&[(DOWN, 100), ("", 200)], &[held, "c"])];
            assert_eq!(text(&table.concat()), "a\tb\n\tc", "{held}");
            assert_eq!(text(&row(&[(A, 100), (ACROSS, 200), ("", 300)], &["a", held, "c"])), "a\tc", "{held}");
        }
        let inner = nested(2, &[("", 50), ("", 90)], &["x", "y"]) + &nested(2, &[("", 50), ("", 90)], &["z", "w"]);
        let table = row(&[(D, 100), ("", 200)], &["a", "b"]) + &defs(&[(DOWN, 100), ("", 200)]) + &inner + r"\pard\intbl v\cell c\cell\row ";
        assert_eq!(text(&table), "a\tb\n\tc");
    }

    #[test]
    fn a_covered_cell_gives_no_warnings_and_its_notes_do_not_count() {
        for held in [
            r"x\chftn{\footnote\chftn n}",
            r"x\chftn{\footnote\ftnalt\trowd\cellx50\pard\intbl\chftn n\cell m\cell\row}y",
            r"{\footnote{\footnote n}{\header h}}",
            r"{\v{\footnote n}}{\deleted d}{\revised r}",
            r"\chpgn{\field{\*\fldinst PAGE}}",
        ] {
            let table = row(&[(A, 100), (ACROSS, 200), ("", 300)], &["a", held, r"\pard\intbl b\chftn{\footnote\chftn  m}"]);
            let (story, warnings) = import(format!(r"{{\rtf1\ansi {table}}}").as_bytes(), "file.place").unwrap();
            assert_eq!(story.plain_text(), "a\tb1\n1 m", "{held}");
            assert_eq!(warnings, Vec::<String>::new(), "{held}");
        }
    }

    #[test]
    fn the_tables_in_a_note_or_a_header_are_its_own() {
        let inner = r"\trowd\clmgf\cellx50\clmrg\cellx90\pard\intbl n\cell y\cell\row";
        let first = format!(r"a{{\footnote{inner}}}");
        assert_eq!(text(&row(&[(A, 100), (ACROSS, 200), ("", 300)], &[&first, "x", "b"])), "a\tb\nn");
        // The note's rows end no set of the table around it.
        let table = [row(&[(D, 100), ("", 200)], &["a", &format!(r"b{{\footnote{inner}\pard z}}")]), row(&[(DOWN, 100), ("", 200)], &["x", "c"])];
        assert_eq!(text(&table.concat()), "a\tb\n\tc\nn\nz");
        let header = row(&[(A, 100), (ACROSS, 200), ("", 300)], &["a", "x", "b"]);
        assert_eq!(text(&format!(r"{{\header {header}}}t")), "t\na\tb");
    }

    #[test]
    fn a_blank_paragraph_or_a_hidden_nested_row_keeps_the_tab_before_it() {
        let table = [row(&[(D, 100), ("", 200)], &["a", "b"]), row(&[(DOWN, 100), ("", 200)], &["x", r"\par c"])];
        assert_eq!(text(&table.concat()), "a\tb\n\t\nc");
        assert_eq!(text(&row(&[("", 100), ("", 200)], &["a", r"\line b"])), "a\t\nb");
        let inner = r"\pard\intbl\itap2{\v x\nestcell}{\*\nesttableprops\trowd\cellx50\nestrow}\pard\intbl b";
        assert_eq!(text(&row(&[("", 100), ("", 200)], &["a", inner])), "a\t\nb");
        // A cell without `\itap` is one of the row that ends after it.
        let deep = r"\pard\intbl\itap3 p\nestcell\pard\intbl q\nestcell\pard\intbl\itap3{\*\nesttableprops\trowd\cellx50\cellx90\nestrow}b";
        assert_eq!(text(deep), "p\tq\nb");
    }

    #[test]
    fn text_after_a_covered_cell_has_its_own_paragraph() {
        let numbered = r"\pard\intbl{\*\pn\pnlvlbody\pndec\pnstart1{\pntxta .}}a";
        let table = defs(&[(A, 100), (ACROSS, 200)]) + &cells(&[numbered, r"\pard\intbl x"]) + r"y\row\pard b";
        assert_eq!(text(&table), "1. a\ty\nb");
    }

    #[test]
    fn a_cell_with_only_a_note_keeps_its_own_paragraph() {
        // The mark of the cell with the note is hidden, and a covered cell's mark ends it.
        let item = r"\pard\intbl{\*\pn\pnlvlbody\pndec\pnstart1{\pntxta .}}a";
        let table = row(&[("", 100), (A, 200), (ACROSS, 300)], &[item, r"\pard\intbl{\footnote n}{\v\cell}x"]);
        assert_eq!(text(&(table + r"\pard b")), "1. a\t\nb\nn");
        // Neither the text before the cell nor the hidden mark formats it.
        let cell = r"\pard\plain\intbl\fs20{\footnote n}{\v\fs96 h\cell}x\cell\row\pard\plain b";
        let body = [r"\pard\fs96 a\par ", &defs(&[(A, 100), (ACROSS, 200)]), cell].concat();
        let (story, _) = import(format!(r"{{\rtf1\ansi {body}}}").as_bytes(), "file.place").unwrap();
        let runs: Vec<_> = story.runs.iter().take(2).map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("a\n", 48.0), ("\n", 10.0)]);
    }

    #[test]
    fn deleted_marks_keep_the_place_of_their_cells() {
        let across = [(A, 100), (ACROSS, 200), ("", 300)];
        // A cell whose mark is deleted starts no set, so the cell after it keeps its text, which the text
        // before the mark joins.
        assert_eq!(text(&row(&across, &[r"a{\deleted\cell}x", "c"])), "ax\tc");
        assert_eq!(text(&row(&across, &["a", r"x{\deleted\cell}c"])), "a\tc");
        // The cells of two rows stay apart when the mark between them is deleted.
        let table = defs(&across) + &cells(&["a", "x", "b"]) + r"{\deleted\row}" + &row(&across, &["c", "y", "d"]);
        assert_eq!(text(&table), "a\tb\tc\td");
    }

    #[test]
    fn a_group_that_begins_in_a_covered_cell_hides_no_text_after_it() {
        let covered = defs(&[(A, 100), (ACROSS, 200), ("", 300)]);
        assert_eq!(text(&(covered.clone() + r"\pard\intbl a\cell{x\cell b}\cell\row after")), "a\tb\nafter");
        let field = r"\pard\intbl a\cell{\field{\*\fldinst PAGE}{\fldrslt x\cell b}}\cell\row after";
        assert_eq!(text(&(covered + field)), "a\tb\nafter");
    }

    #[test]
    fn a_covered_cell_does_not_count_in_lists() {
        let lists = concat!(
            r"{\*\listtable{\list{\listlevel\levelnfcn0\levelstartat1{\leveltext\'02\'00.;}{\levelnumbers\'01;}}\listid1}}",
            r"{\*\listoverridetable{\listoverride\listid1\listoverridecount0\ls1}}"
        );
        let item = |text: &str| format!(r"\pard\intbl\ls1 {text}");
        let (one, two, three) = (item("a"), item("x"), item("b"));
        let table = row(&[(A, 100), (ACROSS, 200), ("", 300)], &[&one, &two, &three]);
        assert_eq!(text(&[lists, &table].concat()), "1. a\t2. b");
        let table = row(&[(D, 100), ("", 200)], &[&one, r"\pard\intbl c"]) + &row(&[(DOWN, 100), ("", 200)], &[&two, &three]);
        assert_eq!(text(&[lists, &table].concat()), "1. a\tc\n\t2. b");
    }

    #[test]
    fn the_tab_to_a_blank_cell_has_the_formatting_before_it() {
        let table = row(&[("", 100), (D, 200), ("", 300)], &["a", "b", "c"])
            + &row(&[("", 100), (DOWN, 200), ("", 300)], &[r"\b\ul d", r"\plain\fs96 x", r"\plain e"]);
        let story = read(&table);
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str(), r.style.size, r.style.underline)).collect();
        let expected =
            [("a\tb\tc\n", "Regular", 12.0, false), ("d", "Bold", 12.0, true), ("\t", "Bold", 12.0, false), ("\te", "Regular", 12.0, false)];
        assert_eq!(runs, expected);
        assert_eq!(story.paras.len(), 2);
        // A row that starts with blank cells takes the formatting of the row before it.
        let table = row(&[(D, 100), (D, 200), ("", 300)], &[r"\fs16 a", "b", "c"])
            + &row(&[(DOWN, 100), (DOWN, 200), ("", 300)], &[r"\fs96 x", "y", r"\fs16 d"]);
        let story = read(&table);
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("a\tb\tc\n\t\td", 8.0)]);
        // The hidden cell before the blank one doesn't format its tab.
        let table =
            row(&[("", 100), ("", 200), (D, 300)], &["a", "b", "c"]) + &row(&[("", 100), ("", 200), (DOWN, 300)], &["d", r"{\v\fs96 e\cell}x"]);
        let story = read(&table);
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("a\tb\tc\nd\t", 12.0)]);
    }

    #[test]
    fn a_row_does_not_take_the_formatting_of_a_covered_cell() {
        for (before_end, justify) in [("", Justify::Center), (r"\pard\intbl\qj", Justify::JustifyLeft)] {
            let table = r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl\qc a\cell\pard\intbl\qr\sb400{\fs96 x}\fs96\cell";
            let story = read(&[table, before_end, r"\row\pard\plain b"].concat());
            let justified: Vec<_> = story.paras.iter().map(|p| (p.justify, p.space_before)).collect();
            assert_eq!(justified, [(justify, 0.0), (Justify::Left, 0.0)], "{before_end}");
            let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
            assert_eq!(runs, [("a\nb", 12.0)], "{before_end}");
        }
        // The row's own formatting counts, also when it is that of the covered cell.
        let own = r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl\qc a\cell\pard\intbl\qr x\cell\pard\intbl\qr\row\pard b";
        assert_eq!(read(own).paras.first().map(|p| p.justify), Some(Justify::Right));
        // The covered cell's mark is hidden, and its text isn't.
        let story = read(r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl a\cell\fs96 x{\v\cell}\row\pard\plain b");
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("a\nb", 12.0)]);
        // The first cell's mark is hidden.
        let hidden = r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl\qc\fs40 a{\v\cell}x\cell\row\pard\plain b";
        let story = read(hidden);
        assert_eq!(story.paras.first().map(|p| p.justify), Some(Justify::Center));
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("a\n", 20.0), ("b", 12.0)]);
        // The hidden text at the end of the first cell doesn't format the row's end.
        let story = read(&(row(&[(A, 100), (ACROSS, 200)], &[r"a{\v\fs96 h\cell}x"]) + r"\pard b"));
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("a\nb", 12.0)]);
        let hidden = r"{\v\pard\intbl\qr h\cell}x";
        let story = read(&(row(&[("", 100), ("", 200), (A, 300), (ACROSS, 400)], &["a", "b", hidden]) + r"\pard c"));
        let justified: Vec<_> = story.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justified, [Justify::Left, Justify::Left]);
        // Neither does a hidden cell after one with text and a hidden mark.
        let hidden = r"\trowd\cellx100\clmgf\cellx200\clmrg\cellx300\pard\intbl a{\v\cell}{\v\pard\intbl\qr h\cell}x\cell\row\pard b";
        let justified: Vec<_> = read(hidden).paras.iter().map(|p| p.justify).collect();
        assert_eq!(justified, [Justify::Left, Justify::Left]);
        // The last paragraph of the first cell is blank, and its formatting isn't that of the row before.
        let table =
            r"\trowd\cellx100\pard\intbl\fs96 c\cell\row\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl\qc\fs20 a\par{\v\cell}x\cell\row\pard b";
        let story = read(table);
        let justified: Vec<_> = story.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justified, [Justify::Left, Justify::Center, Justify::Center, Justify::Left]);
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("c\n", 48.0), ("a\n\nb", 10.0)]);
        // `\pard` and `\plain` in a group count up to its end.
        let story = read(r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl\qc a\cell\pard\intbl\qr\fs96 x\cell{\pard\plain\v h}\row\pard\plain b");
        let justified: Vec<_> = story.paras.iter().map(|p| p.justify).collect();
        assert_eq!(justified, [Justify::Center, Justify::Left]);
        let runs: Vec<_> = story.runs.iter().map(|r| (r.text.as_str(), r.style.size)).collect();
        assert_eq!(runs, [("a\nb", 12.0)]);
    }

    #[test]
    fn the_last_paragraph_does_not_take_the_formatting_of_a_covered_cell() {
        // The row's mark is hidden, so its paragraph is the last one.
        let story = read(r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl a\cell\pard\intbl\qr\li2000 x\cell{\v\row}");
        let paras: Vec<_> = story.paras.iter().map(|p| (p.justify, p.left_indent)).collect();
        assert_eq!(paras, [(Justify::Left, 0.0)]);
        let numbered = r"a{\v\cell}{\*\pn\pnlvlbody\pndec\pnstart1{\pntxta .}}x{\v\cell}{\v\row}";
        assert_eq!(text(&[r"\trowd\clmgf\cellx100\clmrg\cellx200\pard\intbl ", numbered].concat()), "a");
    }

    #[test]
    fn hidden_marks_keep_the_place_of_their_cells() {
        // The second cell's mark is hidden with its text.
        let table = row(&[("", 100), ("", 200), (A, 300), (ACROSS, 400)], &["a", r"{\v b\cell}c", "x"]);
        assert_eq!(text(&table), "a\tc");
        let rows = r"\trowd\clvmgf\cellx100\cellx200\pard\intbl a\cell b\cell\row{\v\trowd\clvmrg\cellx100\cellx200 x\cell y\cell\row}";
        assert_eq!(text(&[rows, &row(&[(DOWN, 100), ("", 200)], &["z", "c"])].concat()), "a\tb\n\tc");
        // The mark of a covered cell ends the first one, whose own is hidden.
        let across = [(A, 100), (ACROSS, 200), ("", 300)];
        assert_eq!(text(&row(&across, &[r"{\listtext 1)\tab}a{\v\cell}{\listtext 2)\tab}x", "c"])), "1) a\tc");
        assert_eq!(text(&row(&across, &[r"{\v a\cell}x", "c"])), "\tc");
        let both = row(&[(r"\clmgf\clvmgf", 100), (r"\clmrg\clvmgf", 200), ("", 300)], &["a", "x", "b"])
            + &row(&[(r"\clmgf\clvmrg", 100), (r"\clmrg\clvmrg", 200), ("", 300)], &[r"{\v y\cell}z", "c"]);
        assert_eq!(text(&both), "a\tb\n\tc");
        // A nested cell's mark in a covered cell doesn't end the cell before that one.
        let table = row(&[("", 100), (D, 200), ("", 300)], &["a", "b", "c"])
            + &defs(&[("", 100), (DOWN, 200), ("", 300)])
            + r"\pard\intbl{\v h\cell}"
            + &nested(2, &[("", 50), ("", 90)], &["y", "z"])
            + r"\pard\intbl x\cell d\cell\row ";
        assert_eq!(text(&table), "a\tb\tc\n\td");
        // The marker of a cell without visible text isn't placed in another one.
        let marked = row(&[("", 100), (D, 200), ("", 300)], &["b", "d", "e"])
            + &row(&[("", 100), (DOWN, 200), ("", 300)], &[r"{\listtext 1)\tab}{\v\cell}x", "c"]);
        assert_eq!(text(&marked), "b\td\te\n\tc");
        // The first cell's text keeps its marker.
        let marked = row(&[("", 100), (D, 200), ("", 300)], &["b", "d", "e"])
            + &row(&[("", 100), (DOWN, 200), ("", 300)], &[r"{\listtext 1)\tab}a{\v\cell}x", r"{\listtext 2)\tab}c"]);
        assert_eq!(text(&marked), "b\td\te\n1) a\t2) c");
    }

    /// A table of three columns, whose cells have the words `merges` and their row and column as text
    /// ("r0c1"). `deleted` are the rows and columns of the cells deleted with their marks.
    fn with_deleted(merges: &[[&str; 3]], deleted: &[(usize, usize)]) -> String {
        let row = |(r, words): (usize, &[&str; 3])| {
            let cell = |c: usize| if deleted.contains(&(r, c)) { format!(r"{{\deleted r{r}c{c}\cell}}") } else { format!(r"r{r}c{c}\cell ") };
            defs(&[(words[0], 100), (words[1], 200), (words[2], 300)]) + r"\pard\intbl " + &(0..3).map(cell).collect::<String>() + r"\row "
        };
        merges.iter().enumerate().map(row).collect()
    }

    #[test]
    fn a_deleted_cell_starts_no_set_and_ends_none() {
        let below = [r"\clmgf\clvmrg", r"\clmrg\clvmrg", ""];
        let block = [[r"\clmgf\clvmgf", r"\clmrg\clvmgf", ""], below, below];
        let down = [[D, "", ""], [DOWN, "", ""], [DOWN, "", ""]];
        let whole = "r0c0\tr0c2\n\tr1c2\n\tr2c2";
        assert_eq!(text(&with_deleted(&block, &[])), whole);
        // One cell of the block's second row, and the second cell of its first one.
        for deleted in [(1, 0), (1, 1), (0, 1)] {
            assert_eq!(text(&with_deleted(&block, &[deleted])), whole, "{deleted:?}");
        }
        // Without the first cell of the block, the one after it has other edges than the sets below it.
        assert_eq!(text(&with_deleted(&block, &[(0, 0)])), "r0c1\tr0c2\nr1c0\tr1c2\n\tr2c2");
        assert_eq!(text(&with_deleted(&block, &[(0, 0), (1, 0)])), "r0c1\tr0c2\n\tr1c2\nr2c0\tr2c2");
        // All cells of a set leave no blank cell, and those of a row, whose own mark is not deleted, a blank line.
        assert_eq!(text(&with_deleted(&block, &[(1, 0), (1, 1)])), "r0c0\tr0c2\nr1c2\n\tr2c2");
        assert_eq!(text(&with_deleted(&block, &[(1, 0), (1, 1), (1, 2)])), "r0c0\tr0c2\n\n\tr2c2");
        // The first cell of a set merged down.
        assert_eq!(text(&with_deleted(&down, &[(0, 0)])), "r0c1\tr0c2\nr1c0\tr1c1\tr1c2\n\tr2c1\tr2c2");
    }

    #[test]
    fn a_cell_whose_definition_is_deleted_is_left_out() {
        let gone = r"\cldel\cldelauth1\cldeldttm1";
        let (_, warnings) = import(format!(r"{{\rtf1\ansi {}}}", row(&[(gone, 100), ("", 200)], &["x", "b"])).as_bytes(), "file.place").unwrap();
        assert_eq!(warnings, ["the RTF file's tracked changes were accepted: deleted text was left out and inserted text kept"]);
        assert_eq!(text(&row(&[(gone, 100), ("", 200)], &["x", "b"])), "b");
        assert_eq!(text(&(row(&[("", 100), (gone, 200)], &["a", "x"]) + r"\pard b")), "a\nb");
        // A note in it is not counted.
        let note = row(&[("", 100), (gone, 200)], &["a", r"x\par y\chftn{\footnote\chftn  n}"]) + r"\pard b\chftn{\footnote\chftn  z}";
        assert_eq!(text(&note), "a\nb1\n1 z");
        assert_eq!(text(&(nested(2, &[(gone, 50), ("", 90)], &["x", "b"]) + r"\pard after")), "b\nafter");
        // The cell after it starts the rest of a set merged across.
        assert_eq!(text(&row(&[(r"\cldel\clmgf", 100), (ACROSS, 200), ("", 300)], &["x", "b", "c"])), "b\tc");
        // It doesn't end a cell before it whose mark is hidden.
        assert_eq!(text(&row(&[("", 100), (gone, 200), ("", 300)], &[r"a{\v\cell}x", "c"])), "ac");
        // A row of such cells is no row, and the cells below it continue the sets above it.
        let table =
            row(&[(D, 100), ("", 200)], &["a", "b"]) + &row(&[(gone, 100), (gone, 200)], &["x", "y"]) + &row(&[(DOWN, 100), ("", 200)], &["z", "c"]);
        assert_eq!(text(&table), "a\tb\n\tc");
        // The text before the table is placed, and so is that before a nested one in its cell.
        let table = row(&[(gone, 100), ("", 200)], &["x", "b"]);
        assert_eq!(text(&(r"\pard Intro\par ".to_string() + &table)), "Intro\nb");
        let inner = nested(2, &[(gone, 50), ("", 90)], &[r"x\par y", "b"]);
        assert_eq!(text(&(r"\pard\intbl outer\par ".to_string() + &inner + r"\pard after")), "outer\nb\nafter");
        let inner = nested(2, &[(gone, 50), (gone, 90)], &["x", "y"]);
        let outer = format!(r"before{{\v\par}}{inner}\pard\intbl  after");
        assert_eq!(text(&row(&[("", 100)], &[&outer])), "before after");
        // The text after its last cell is placed.
        assert_eq!(text(&(defs(&[(gone, 100)]) + r"\pard\intbl x\cell y\row\pard b")), "y\nb");
        assert_eq!(text(&(defs(&[(gone, 100)]) + r"\pard\intbl x\cell\row\pard b")), "b");
    }

    /// Which cell is the deleted one isn't known in a row with more or fewer cells than definitions: all of its
    /// text stays, with a warning.
    #[test]
    fn a_row_that_does_not_match_its_definitions_keeps_deleted_cells_with_a_warning() {
        let accepted = "the RTF file's tracked changes were accepted: deleted text was left out and inserted text kept";
        let kept = "the RTF file's deleted table cells were placed in rows with more or fewer cells than their definitions";
        let header = |table: String| format!(r"{{\header {table}}}\pard z");
        let (gone, two) = ((r"\cldel", 100), ["x", "b"]);
        for (body, placed, warning) in [
            (row(&[gone, ("", 200)], &two), "b", Some(accepted)),
            (row(&[gone, ("", 200)], &["x", "b", "c"]), "x\tb\tc", Some(kept)),
            (row(&[gone, ("", 200), ("", 300)], &two), "x\tb", Some(kept)),
            (row(&[("", 100), ("", 200)], &["x", "b", "c"]), "x\tb\tc", None),
            (nested(2, &[gone], &two) + r"\pard z", "x\tb\nz", Some(kept)),
            // Text before the row's end, without any cell.
            (defs(&[gone]) + r"\pard\intbl x\row\pard z", "x\nz", Some(kept)),
            // In a deleted cell of the row around it, whose text is left out.
            (row(&[gone, ("", 200)], &[&(nested(2, &[gone], &two) + r"\pard\intbl y"), "b"]), "b", Some(accepted)),
        ] {
            let (_, warnings) = import(format!(r"{{\rtf1\ansi {body}}}").as_bytes(), "file.place").unwrap();
            assert_eq!(text(&body), placed, "{body}");
            assert_eq!(warnings, Vec::from_iter(warning), "{body}");
        }
        // A row places deleted cells only when it has text, a note or a cell itself that isn't left out.
        let (empty, more) = (defs(&[gone]), defs(&[gone, ("", 200)]));
        let hidden_row = format!(r"{more}\pard\intbl{{\v x\cell b\cell c\cell\row}}");
        let hidden_cells = format!(r"\pard\intbl\itap2{{\v x\nestcell b\nestcell}}{{\*\nesttableprops{empty}\nestrow}}\pard\intbl y");
        let visible_row = nested(2, &[("", 50)], &["n"]);
        let nested = |text: &str| format!(r"\pard\intbl\itap2 {text}{{\*\nesttableprops{empty}\nestrow}}{{\nonesttables\par}}\pard\intbl y");
        let (inner, hidden) = (nested("x"), nested(r"{\v x}"));
        let (kept_row, blank_row) = (row(&[gone, ("", 200)], &["x", "b", "c"]), row(&[gone, ("", 200)], &["", "", ""]));
        let (note, blank_note) = (format!(r"{{\footnote{kept_row}}}"), format!(r"{{\footnote{blank_row}}}"));
        for (body, warning) in [
            (format!(r"{empty}\row\pard z"), None),
            (format!(r"{empty}\pard\intbl {{\v x}}\row\pard z"), None),
            (format!(r"{empty}\pard\intbl {{\deleted x}}\row\pard z"), Some(accepted)),
            (format!(r"\pard a\par {empty}\row\pard z"), None),
            (row(&[gone, ("", 200)], &[&inner, "b"]), Some(accepted)),
            (row(&[("", 100), ("", 200)], &[&inner, "b"]), Some(kept)),
            // The text before a nested row is that of the cell around it.
            (row(&[("", 100), ("", 200)], &[&format!("a{hidden}"), "b"]), None),
            (row(&[("", 100), ("", 200)], &[&format!(r"a\par{hidden}"), "b"]), None),
            (row(&[("", 100), ("", 200)], &[&format!("a{hidden_cells}"), "b"]), None),
            // Also when its paragraph doesn't say how deep it is.
            (row(&[("", 100), ("", 200)], &[&format!(r"a{{\*\nesttableprops{empty}\nestrow}}"), "b"]), None),
            (row(&[("", 100), ("", 200)], &[&format!(r"a{{\v\nestcell}}{{\*\nesttableprops{more}\nestrow}}"), "b"]), Some(kept)),
            // All of its cells are hidden, and those of the row before it aren't.
            (format!(r"{hidden_row}\pard z"), None),
            (row(&[("", 100)], &["a"]) + &hidden_row + r"\pard z", None),
            // A paragraph in a row may not say that it is in a table.
            (format!(r"{more}\pard x\par{{\v\cell\row}}\pard z"), Some(kept)),
            (format!(r"{empty}\pard x\par\pard\intbl\row\pard z"), Some(kept)),
            // One of its cells isn't, or the row of a table in one.
            (format!(r"{more}\pard\intbl x\cell{{\v b\cell c\cell\row}}\pard z"), Some(kept)),
            (row(&[gone, ("", 200)], &["", "", ""]), Some(kept)),
            (format!(r"{more}{visible_row}\pard\intbl{{\v\cell\row}}\pard z"), Some(kept)),
            // The visible mark of a merged cell ends the cell before it.
            (
                format!(
                    r"{more}\pard\intbl\itap2{{\v x\nestcell}}y\nestcell{{\v{{\*\nesttableprops{}\nestrow}}\pard\intbl\cell\row}}\pard z",
                    defs(&[(A, 50), (ACROSS, 90)])
                ),
                Some(kept),
            ),
            // A note, unless it is blank or in the cell around the row.
            (format!(r"{empty}\pard\intbl{{\footnote n}}\row\pard z"), Some(kept)),
            (format!(r"{empty}\pard\intbl{{\footnote }}\row\pard z"), None),
            (format!(r"{more}\pard\intbl{{\footnote n}}{{\v\cell b\cell c\cell\row}}\pard z"), Some(kept)),
            (row(&[("", 100), ("", 200)], &[&nested(r"{\footnote n}"), "b"]), Some(kept)),
            (row(&[("", 100), ("", 200)], &[&format!(r"{{\footnote n}}{hidden}"), "b"]), None),
            // The text around a note isn't that of the rows in it.
            (row(&[("", 100)], &[&format!(r"a{{\footnote{hidden_row}\pard n}}")]), None),
            // A note without text is left out with its cells. One with text and the rows before it are not.
            (format!("z{blank_note}"), None),
            (format!("z{note}"), Some(kept)),
            (format!("z{note}{blank_note}"), Some(kept)),
            (format!(r"{kept_row}\pard z{blank_note}"), Some(kept)),
            (format!(r"{kept_row}\pard z{{\footnote n}}"), Some(kept)),
        ] {
            let (_, warnings) = import(format!(r"{{\rtf1\ansi {body}}}").as_bytes(), "file.place").unwrap();
            assert_eq!(warnings, Vec::from_iter(warning), "{body}");
        }
        // A header without text is left out with its cells, and its notes stay.
        let with_note = |note: &str| format!(r"{blank_row}\pard {note}");
        for (table, count) in [(kept_row, 1), (blank_row.clone(), 0), (with_note(r"{\footnote n}"), 0), (with_note(&note), 1)] {
            let body = header(table);
            let (_, warnings) = import(format!(r"{{\rtf1\ansi {body}}}").as_bytes(), "file.place").unwrap();
            assert_eq!(warnings.iter().filter(|w| *w == kept).count(), count, "{body}: {warnings:?}");
        }
    }

    #[test]
    fn cells_with_edges_a_few_twips_apart_are_merged_down() {
        let table = |right: i32| row(&[(D, 100), ("", 200)], &["a", "b"]) + &row(&[(DOWN, right), ("", 200)], &["x", "c"]);
        assert_eq!(text(&table(103)), "a\tb\n\tc");
        assert_eq!(text(&table(104)), "a\tb\nx\tc");
    }

    #[test]
    fn cells_past_the_most_that_are_read_keep_their_text() {
        let table = |defined: usize, cells: usize| {
            let definitions: Vec<_> = (1..=defined).map(|i| (if i == 1 { A } else { ACROSS }, i as i32)).collect();
            row(&definitions, &vec!["x"; cells])
        };
        assert_eq!(text(&table(MAX_CELLS, MAX_CELLS)), "x");
        assert_eq!(text(&table(MAX_CELLS + 1, MAX_CELLS + 1)), "x\tx");
        // The cells and definitions past the most are counted: a row with more of one merges none.
        for (defined, cells) in [(MAX_CELLS, MAX_CELLS + 1), (MAX_CELLS + 1, MAX_CELLS), (MAX_CELLS + 1, MAX_CELLS + 2)] {
            assert_eq!(text(&table(defined, cells)), vec!["x"; cells].join("\t"), "{defined} definitions");
        }
        // The places of the cells after them are not kept.
        let mut scan = Scan::default();
        for _ in 0..MAX_CELLS * 2 {
            scan.end_cell(1, false);
        }
        assert_eq!(scan.tables.first().map(|t| t.ended.len()), Some(MAX_CELLS));
    }

    #[test]
    fn tables_nested_past_the_most_that_are_read_keep_their_text() {
        let table = |depth: usize| nested(depth, &[(A, 50), (ACROSS, 90)], &["a", "b"]) + r"\pard after";
        assert_eq!(text(&table(MAX_NESTED)), "a\nafter");
        assert_eq!(text(&table(MAX_NESTED + 1)), "a\tb\nafter");
        assert_eq!(text(&table(i32::MAX as usize)), "a\tb\nafter");
    }

    /// The paragraphs of covered cells don't count toward the most that are placed.
    #[test]
    fn covered_paragraphs_are_not_counted() {
        let held = "x\\par ".repeat(MAX_PARAGRAPHS + 1);
        assert_eq!(text(&row(&[(A, 100), (ACROSS, 200), ("", 300)], &["a", &held, "b"])), "a\tb");
    }

    #[test]
    fn only_a_file_with_covered_cells_is_read_twice() {
        assert!(has_covered_cells(br"{\rtf1\trowd\clmgf\cellx1\clmrg\cellx2"));
        assert!(has_covered_cells(br"\clvmrg"));
        assert!(has_covered_cells(br"\cldel"));
        assert!(!has_covered_cells(br"{\rtf1\trowd\clmgf\clvmgf\cellx1 clmrg"));
        assert!(!has_covered_cells(b""));
    }
}
