//! The merged cells of the tables in a Word document: those of WordprocessingML (`w:tbl`) and of
//! DrawingML (`a:tbl`, [`super::shape_text`]).
//!
//! - In a `w:tbl`, `w:hMerge` merges a cell with the one before it in its row, and `w:vMerge` with the one
//!   above it: `restart` starts a merged set, and any other value, or none, continues it. `w:gridSpan` is
//!   how many columns of the table's grid a cell takes, and `w:gridBefore` how many its row skips. The
//!   properties before a tracked change (`w:tcPrChange`) and the record of a tracked merge
//!   (`w:cellMerge`) are not read.
//! - In an `a:tbl`, `gridSpan` and `rowSpan` start a set, and `hMerge` and `vMerge` continue it. The
//!   cells with `hMerge` after one with `vMerge` continue it even if it has no `gridSpan`. Each cell takes
//!   one column.
//! - The contents of a set are those of its first cell. The other cells are covered: [MS-DOC] says of their
//!   counterparts in a binary Word document (`horzMerge` in §2.9.317, and §2.9.342) that their own contents
//!   are not rendered. The rows keep them, for the fields that begin or end in them.
//! - A cell that continues a set to its left is no cell of its own, as with `w:gridSpan`, and a covered cell
//!   below another is blank.
//! - A cell that continues no set keeps its contents, and the cells after it can continue the set that it
//!   starts: §17.18.57 ignores `continue` where the cell before says neither `continue` nor `restart`.
//!   [MS-OI29500] §2.1 adds that Word tries to use it in `w:vMerge` where no cell has `restart`. The cell
//!   above is the one that takes the same columns of the grid, which §17.4.84 requires of a set. In an
//!   `a:tbl`, whose cells in a set all say so with `hMerge` or `vMerge`, it is the one above the first
//!   column.
//! - A deleted cell (`w:cellDel`) takes its columns, but is no cell of its row and starts no set: the cell
//!   after it starts the rest of a set merged across. The first cell of a set merged across that the set
//!   above covers, with the columns of all its cells, stays in it when it is deleted, so that the set goes
//!   on below. A deleted row, or one whose cells are all deleted, is no row: the cells above and below it
//!   are next to each other. These are VectorCraft's own rules.
//!
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.verticalmerge>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.horizontalmerge>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.gridspan>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.gridbefore>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.celldeletion>
//! - <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/70e3977f-3686-456a-896f-b98b9a3be08e>
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/11bf5b1c-943f-421d-bbf3-39088cd1b8dd>
//! - <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-doc/1af35534-516e-4b58-986e-f2084bd6d56f>

use super::pictures::number;
use super::shape_text::is_on;
use super::{El, attr, child, items, local};

/// The rows of a table, each what it has, in the document's order.
pub(super) type Rows<'a> = Vec<Vec<Content<'a>>>;

/// What a row of a table has.
#[derive(Clone, Copy)]
pub(super) enum Content<'a> {
    /// A cell with its contents.
    Placed(&'a El),
    /// A blank cell: it is covered by the one above it.
    Covered(&'a El),
    /// No cell of its own: it continues the one to its left.
    Across(&'a El),
    /// No cell: a deleted cell or a deleted row.
    Deleted(&'a El),
}

impl<'a> Content<'a> {
    /// Does its row have a cell here?
    pub(super) fn is_cell(self) -> bool {
        matches!(self, Self::Placed(_) | Self::Covered(_))
    }

    /// The cell whose contents are placed.
    pub(super) fn placed(self) -> Option<&'a El> {
        if let Self::Placed(cell) = self { Some(cell) } else { None }
    }
}

/// A cell's place in a set of cells merged in one direction.
#[derive(Clone, Copy, PartialEq)]
enum Merge {
    /// In no set.
    No,
    First,
    /// In the set of the cell before it.
    Next,
}

/// A cell as its row gives it.
struct Cell<'a> {
    el: &'a El,
    /// How many columns of the table's grid it takes.
    columns: u32,
    across: Merge,
    down: Merge,
    /// It is left out, and only takes its columns.
    deleted: bool,
}

/// The first column of a cell and the one after its last.
type Columns = (u64, u64);

/// The rows of a table as they are read.
#[derive(Default)]
struct Table<'a> {
    rows: Rows<'a>,
    /// The columns of the last row's cells that are in a set with the cells above or below them, from the
    /// first column on.
    sets: Vec<Columns>,
    /// A cell continues the set above its first column, whichever columns the set has.
    within: bool,
}

impl<'a> Table<'a> {
    /// Adds a row of `cells` that starts after `skipped` columns. One of deleted cells only is no row for the
    /// cells below it.
    fn row(&mut self, skipped: u32, cells: impl Iterator<Item = Cell<'a>>) {
        // The cells, each with its columns and where a set merged across the row that starts with it ends.
        let mut column = u64::from(skipped);
        let mut cells: Vec<(Cell<'a>, Columns, u64)> = cells
            .map(|cell| {
                let start = column;
                column = start.saturating_add(u64::from(cell.columns.max(1)));
                (cell, (start, column), column)
            })
            .collect();
        let mut next = None;
        for (cell, _, end) in cells.iter_mut().rev() {
            *end = next.filter(|_| cell.across != Merge::No).unwrap_or(*end);
            next = (cell.across == Merge::Next).then_some(*end);
        }
        let mut above = self.sets.iter().peekable();
        let mut covers = |down: Merge, columns: Columns| {
            while above.next_if(|set| set.1 <= columns.0).is_some() {}
            down == Merge::Next && above.peek().is_some_and(|set| **set == columns || (self.within && set.0 <= columns.0))
        };
        let (mut row, mut sets) = (vec![], vec![]);
        // Whether the cell before is in a set merged across, and whether that set has its place in `row`.
        let (mut in_set, mut placed) = (false, false);
        for (cell, own, end) in cells {
            if in_set && cell.across == Merge::Next {
                row.push(match (cell.deleted, placed) {
                    (true, _) => Content::Deleted(cell.el),
                    (false, true) => Content::Across(cell.el),
                    // The cells before it in a set that the one above covers are deleted.
                    (false, false) => Content::Covered(cell.el),
                });
                placed |= !cell.deleted;
                continue;
            }
            let set = (own.0, end);
            let alone = cell.deleted && !covers(cell.down, set);
            let columns = if alone { own } else { set };
            let covered = covers(cell.down, columns);
            if covered || (cell.down != Merge::No && !cell.deleted) {
                sets.push(columns);
            }
            row.push(match (cell.deleted, covered) {
                (true, _) => Content::Deleted(cell.el),
                (false, true) => Content::Covered(cell.el),
                (false, false) => Content::Placed(cell.el),
            });
            (in_set, placed) = (cell.across != Merge::No && !alone, !cell.deleted);
        }
        if row.iter().any(|content| content.is_cell()) {
            self.sets = sets;
        }
        self.rows.push(row);
    }
}

/// The rows of the table `tbl` (`w:tbl`). Those deleted with Track Changes have no cells.
pub(super) fn word_rows(tbl: &El, depth: usize) -> Rows<'_> {
    // A row that skips more columns than the grid has skips none (§17.4.15).
    let grid = child(tbl, "tblGrid").map(|n| n.elements().filter(|c| local(c) == Some("gridCol")).count()).filter(|&n| n > 0);
    let count = |n: &El| attr(n, "val").and_then(|v| v.trim().parse::<u32>().ok());
    let mut table = Table::default();
    for row in items(tbl, "tr", depth) {
        let props = child(row, "trPr");
        if props.is_some_and(|p| child(p, "del").is_some()) {
            table.rows.push(vec![Content::Deleted(row)]);
            continue;
        }
        let skipped = props
            .and_then(|p| child(p, "gridBefore"))
            .and_then(count)
            .filter(|&n| grid.is_none_or(|grid| u64::from(n) <= grid as u64))
            .unwrap_or_default();
        let cells = items(row, "tc", depth).into_iter().map(|el| {
            let prop = |name: &str| child(el, "tcPr").and_then(|p| child(p, name));
            let merge = |name: &str| match prop(name).map(|n| attr(n, "val")) {
                None => Merge::No,
                Some(Some("restart")) => Merge::First,
                Some(_) => Merge::Next,
            };
            Cell {
                el,
                columns: prop("gridSpan").and_then(count).unwrap_or(1),
                across: merge("hMerge"),
                down: merge("vMerge"),
                deleted: prop("cellDel").is_some(),
            }
        });
        table.row(skipped, cells);
    }
    table.rows
}

/// The rows of the table `tbl` (`a:tbl`).
pub(super) fn shape_rows(tbl: &El) -> Rows<'_> {
    let mut table = Table { within: true, ..Table::default() };
    for row in tbl.elements().filter(|n| n.name == "a:tr") {
        let cells = row.elements().filter(|n| n.name == "a:tc").map(|el| {
            let merge = |starts: bool, continues: &str| match is_on(el, continues) {
                Some(true) => Merge::Next,
                _ if starts => Merge::First,
                _ => Merge::No,
            };
            let spans = |name: &str| number(el, name).is_some_and(|v| v > 1.0);
            let down = merge(spans("rowSpan"), "vMerge");
            // A covered cell may leave out how many columns the set above it has.
            let across = merge(spans("gridSpan") || down == Merge::Next, "hMerge");
            Cell { el, columns: 1, across, down, deleted: false }
        });
        table.row(0, cells);
    }
    table.rows
}
