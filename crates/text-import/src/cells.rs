//! Which cells of a table's rows are covered by merged cells, as Word 97-2003 documents ([`super::doc`])
//! and RTF files ([`super::rtf`]) share it.
//!
//! - The contents of a set of merged cells are those of its first cell. A cell that continues a set to its
//!   left is no cell of its own, and one that continues a set above it is blank.
//! - The cell above is the one with the same edges, or with edges that differ by at most [`NEAR`] twips.
//!   The older specification of the Word 97-2007 format says of `fVertMerge` that cells can only be merged
//!   down when their left and right boundaries are nearly identical, and differ by at most 3
//!   (<https://download.microsoft.com/download/0/b/e/0be8bdd7-e5e8-422a-abfd-4342ed7ad886/word97-2007binaryfileformat(doc)specification.pdf>).
//!   All cells of a set are compared with its first one. The RTF specification names no such distance, and
//!   that an RTF file has the same one is VectorCraft's own rule.
//! - A cell that continues no set keeps its contents, and the cells after it can continue the set that it
//!   starts.
//! - A deleted cell starts no set: the cell after it starts the rest of a set merged across. The first cell
//!   of a set merged across that the set above covers, with the edges of all its cells, stays in it when it
//!   is deleted, so that the set goes on below. A row whose cells are all deleted is no row of its table:
//!   the cells above and below it are next to each other. These are VectorCraft's own rules.

/// The most twips between the edges of cells that are merged down.
const NEAR: i32 = 3;

/// A cell's place in a set of cells merged in one direction.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Merge {
    /// In no set.
    #[default]
    No,
    First,
    /// In the set of the cell before it.
    Next,
}

/// The left and right edges of a cell or a set of cells, in twips.
type Edges = (i32, i32);

/// A cell of a row that has ended.
#[derive(Clone, Copy, Debug)]
pub(super) struct RowCell {
    pub(super) edges: Edges,
    pub(super) across: Merge,
    pub(super) down: Merge,
    pub(super) deleted: bool,
}

/// What a cell of a row shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Contents {
    /// Its own contents.
    Placed,
    /// Nothing: the cell above it covers it.
    Blank,
    /// Nothing, and it is no cell of its own: it continues the one to its left.
    Across,
}

/// The last row's cells that are in a set with the cells above or below them, from the left on: the edges of
/// each, and those of the first cell of its set.
#[derive(Default)]
pub(super) struct Sets(Vec<(Edges, Edges)>);

impl Sets {
    /// Ends a row of `cells`, whose edges don't go back: what each of them shows.
    pub(super) fn end_row(&mut self, cells: &[RowCell]) -> Vec<Contents> {
        let above = std::mem::take(self);
        let mut contents = Vec::with_capacity(cells.len());
        // Whether the cell before is in a set merged across, and whether the cells of a set that the one
        // above covers have all been deleted so far, so that the next one is its blank cell.
        let (mut in_set, mut blank) = (false, false);
        for (cell, end) in cells.iter().zip(ends(cells)) {
            if in_set && cell.across == Merge::Next {
                contents.push(if blank { Contents::Blank } else { Contents::Across });
                blank &= cell.deleted;
                continue;
            }
            let (own, set) = (cell.edges, (cell.edges.0, end));
            let covers = |edges: Edges| if cell.down == Merge::Next { above.at(edges) } else { None };
            // Its own edges first: they can be those of a set without a width, which is before the others.
            let alone = cell.deleted && (covers(own) == Some(own) || covers(set).is_none());
            let edges = if alone { own } else { set };
            let first = covers(edges);
            if first.is_some() || (cell.down != Merge::No && !cell.deleted) {
                self.push((edges, first.unwrap_or(edges)));
            }
            contents.push(if first.is_some() { Contents::Blank } else { Contents::Placed });
            in_set = cell.across != Merge::No && edges == set && (first.is_some() || !cell.deleted);
            blank = first.is_some() && cell.deleted;
        }
        if cells.iter().all(|cell| cell.deleted) {
            *self = above;
        }
        contents
    }

    /// Adds a cell's edges and those of the first cell of its set. Cells without a width can have the same.
    fn push(&mut self, set: (Edges, Edges)) {
        if self.0.last() != Some(&set) {
            self.0.push(set);
        }
    }

    /// The edges of the first cell of the set that a cell with the edges `edges` continues: the same ones,
    /// or else the first ones near them.
    fn at(&self, edges: Edges) -> Option<Edges> {
        let (left, right) = edges;
        // A cell is near the first one of its set, which is near `edges`.
        let from = self.0.partition_point(|(own, _)| own.1 < right.saturating_sub(2 * NEAR));
        let sets = self.0.iter().skip(from).take_while(move |(own, _)| own.1 <= right.saturating_add(2 * NEAR)).map(|&(_, first)| first);
        let near = |set: &Edges| set.0.abs_diff(left) <= NEAR.unsigned_abs() && set.1.abs_diff(right) <= NEAR.unsigned_abs();
        sets.clone().find(|set| *set == edges).or_else(|| sets.clone().find(near))
    }
}

/// The right edge of the set merged across that each of `cells` starts, or its own.
fn ends(cells: &[RowCell]) -> Vec<i32> {
    let mut ends: Vec<i32> = cells.iter().map(|cell| cell.edges.1).collect();
    let mut next = None;
    for (cell, end) in cells.iter().zip(&mut ends).rev() {
        *end = next.filter(|_| cell.across != Merge::No).unwrap_or(*end);
        next = (cell.across == Merge::Next).then_some(*end);
    }
    ends
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of one cell with the edges `edges` that is in a set merged down.
    fn cell(edges: Edges, down: Merge) -> [RowCell; 1] {
        [RowCell { edges, across: Merge::No, down, deleted: false }]
    }

    #[test]
    fn cells_with_edges_at_most_three_twips_apart_are_merged_down() {
        for (edges, contents) in [
            ((1000, 2000), Contents::Blank),
            ((997, 2003), Contents::Blank),
            ((1003, 1997), Contents::Blank),
            ((996, 2000), Contents::Placed),
            ((1000, 2004), Contents::Placed),
        ] {
            let mut sets = Sets::default();
            assert_eq!(sets.end_row(&cell((1000, 2000), Merge::First)), [Contents::Placed]);
            assert_eq!(sets.end_row(&cell(edges, Merge::Next)), [contents], "{edges:?}");
        }
    }

    #[test]
    fn the_cells_of_a_set_are_compared_with_its_first_one() {
        let mut sets = Sets::default();
        assert_eq!(sets.end_row(&cell((0, 1000), Merge::First)), [Contents::Placed]);
        assert_eq!(sets.end_row(&cell((0, 1003), Merge::Next)), [Contents::Blank]);
        // Three twips from the cell above it, and six from the first one.
        assert_eq!(sets.end_row(&cell((0, 1006), Merge::Next)), [Contents::Placed]);
    }

    #[test]
    fn a_set_with_the_same_edges_goes_before_one_near_them() {
        // The first two cells are two twips wide, so the edges of each are near those of the other.
        let edges = [(0, 2), (2, 4), (4, 1000)];
        let row = |down: Merge| edges.map(|edges| RowCell { edges, across: Merge::No, down, deleted: false });
        let mut sets = Sets::default();
        assert_eq!(sets.end_row(&row(Merge::First)), [Contents::Placed; 3]);
        assert_eq!(sets.end_row(&row(Merge::Next)), [Contents::Blank; 3]);
        assert_eq!(sets.0, edges.map(|edges| (edges, edges)));
    }

    #[test]
    fn a_set_is_found_when_the_one_after_it_has_a_first_cell_further_left() {
        let row = |cells: &[(Edges, Merge)]| -> Vec<RowCell> {
            cells.iter().map(|&(edges, down)| RowCell { edges, across: Merge::No, down, deleted: false }).collect()
        };
        let mut sets = Sets::default();
        assert_eq!(sets.end_row(&row(&[((0, 98), Merge::No), ((98, 99), Merge::First)])), [Contents::Placed; 2]);
        // The second cell continues that set, whose right edge is before that of the first cell.
        assert_eq!(sets.end_row(&row(&[((0, 100), Merge::First), ((100, 101), Merge::Next)])), [Contents::Placed, Contents::Blank]);
        assert_eq!(sets.end_row(&row(&[((0, 103), Merge::Next)])), [Contents::Blank]);
    }
}
