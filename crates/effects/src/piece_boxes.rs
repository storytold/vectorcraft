//! The boxes of the pieces of a mesh-warped image, looked up by place.

use std::cell::Cell;

use craft_geom::Rect;

/// The most grid cells in which a box is listed. Boxes that span more cells go in `large`.
const MAX_CELLS: usize = 64;

/// The lookup budget per piece, including pieces without boxes. A grid lookup counts the cells, and
/// their entries and the large boxes above the piece. A direct lookup counts the present boxes above
/// the piece.
/// Two direct passes over 512 fully overlapping boxes compare 511 candidates per piece on average.
const COMPARISONS_PER_BOX: usize = 512;

/// The outline boxes of the pieces that can knock out others, in two grids: a mesh can have tens of
/// thousands of pieces, and each overlaps a few neighbors.
pub struct PieceBoxes {
    boxes: Vec<Option<Rect>>,
    /// The indices of pieces with boxes, in paint order.
    present: Vec<usize>,
    /// The box of all the boxes, cut into cells.
    area: Rect,
    /// A grid whose cells are at least a quarter as long as the box of median length, which keeps distant
    /// boxes apart, and one whose cells are at least as long as that box, which lists each box of a
    /// crowded mesh fewer times. A lookup uses the one that costs less.
    grids: [Grid; 2],
    remaining: Cell<usize>,
}

/// The boxes listed by the cells of the area that they reach.
struct Grid {
    /// The columns and rows of cells: on each axis at most the square root of the number of pieces.
    counts: (usize, usize),
    /// The indices of the boxes that reach each cell, by rows, each list in paint order.
    cells: Vec<Vec<usize>>,
    /// The indices of the boxes that reach more than [`MAX_CELLS`] cells, in paint order.
    large: Vec<usize>,
}

impl PieceBoxes {
    /// The grids of `boxes`, each grown on every side by `margin`, or by half of its own size when that is
    /// less, so that the boxes of a small mesh still meet only their neighbors. A piece without a box
    /// is excluded from the candidate lists.
    pub fn new(boxes: impl Iterator<Item = Option<Rect>>, margin: f64) -> Self {
        let boxes: Vec<Option<Rect>> = boxes.map(|b| b.map(|b| b.inflate(margin.min(b.width() / 2.0), margin.min(b.height() / 2.0)))).collect();
        let area = boxes.iter().flatten().copied().reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        let most = boxes.len().isqrt().clamp(1, 256);
        // How many boxes of median length fit along the area.
        let along = |whole: f64, length: fn(&Rect) -> f64| {
            let mut lengths: Vec<f64> = boxes.iter().flatten().map(length).collect();
            lengths.sort_unstable_by(f64::total_cmp);
            lengths.get(lengths.len() / 2).map(|median| whole / median)
        };
        let (across, down) = (along(area.width(), Rect::width), along(area.height(), Rect::height));
        let grids = [4.0, 1.0].map(|cells_per_box| {
            let count = |fit: Option<f64>| fit.map_or(1, |fit| ((fit * cells_per_box) as usize).clamp(1, most));
            let counts = (count(across), count(down));
            let mut grid = Grid { counts, cells: vec![vec![]; counts.0 * counts.1], large: vec![] };
            for (i, b) in boxes.iter().enumerate() {
                let Some(b) = b else { continue };
                match cells_of(area, counts, *b, MAX_CELLS) {
                    Some(cells) => cells.into_iter().for_each(|cell| grid.cells[cell].push(i)),
                    None => grid.large.push(i),
                }
            }
            grid
        });
        let present = boxes.iter().enumerate().filter_map(|(i, b)| b.is_some().then_some(i)).collect();
        let remaining = Cell::new(boxes.len().saturating_mul(COMPARISONS_PER_BOX));
        PieceBoxes { boxes, present, area, grids, remaining }
    }

    /// The pieces above piece `below` whose boxes overlap or touch `reach`, in paint order.
    /// An absent reach covers every box. The lookup uses a grid when its cells, and their entries and
    /// the large boxes above the piece, together cost less than scanning the present boxes above it.
    /// A reach outside the area of all the boxes costs nothing.
    /// Returns `None` when the budget is empty or cannot cover the chosen lookup.
    pub fn above<'a>(&'a self, below: usize, reach: Option<Rect>) -> Option<Vec<usize>> {
        let meet = |a: Rect, b: Rect| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1;
        if reach.is_some_and(|reach| !meet(reach, self.area)) {
            return Some(vec![]);
        }
        let remaining = self.remaining.get();
        if remaining == 0 {
            return None;
        }
        // Every list is in paint order, so the pieces above are its end.
        let above = |list: &'a [usize]| &list[list.partition_point(|&i| i <= below)..];
        let later = above(&self.present);
        let lookup = |grid: &'a Grid| {
            let cells = cells_of(self.area, grid.counts, reach?, later.len())?;
            let count = cells.len() + cells.iter().map(|&cell| above(&grid.cells[cell]).len()).sum::<usize>() + above(&grid.large).len();
            (count < later.len()).then_some((grid, cells, count))
        };
        let grid = self.grids.iter().filter_map(lookup).min_by_key(|(_, _, count)| *count);
        let count = grid.as_ref().map_or(later.len(), |(_, _, count)| *count);
        self.remaining.set(remaining.saturating_sub(count));
        if count > remaining {
            return None;
        }

        let meets = |i: usize| self.boxes[i].is_some_and(|b| reach.is_none_or(|reach| meet(reach, b)));
        let Some((grid, cells, _)) = grid else {
            return Some(later.iter().copied().filter(|&i| meets(i)).collect());
        };
        let listed = cells.iter().flat_map(|&cell| above(&grid.cells[cell])).chain(above(&grid.large));
        let mut found: Vec<usize> = listed.copied().filter(|&i| meets(i)).collect();
        found.sort_unstable();
        found.dedup();
        Some(found)
    }
}

/// The cells of `area`, cut into `columns` × `rows`, that `b` reaches, those at the edge for a part outside.
/// Returns `None` when the number of cells exceeds `max_cells`.
fn cells_of(area: Rect, (columns, rows): (usize, usize), b: Rect, max_cells: usize) -> Option<Vec<usize>> {
    let along = |v: f64, start: f64, size: f64, count: usize| (((v - start) / size * count as f64) as usize).min(count - 1);
    let (x0, x1) = (along(b.x0, area.x0, area.width(), columns), along(b.x1, area.x0, area.width(), columns));
    let (y0, y1) = (along(b.y0, area.y0, area.height(), rows), along(b.y1, area.y0, area.height(), rows));
    if (x1 + 1).saturating_sub(x0) * (y1 + 1).saturating_sub(y0) > max_cells {
        return None;
    }
    Some((y0..=y1).flat_map(|y| (x0..=x1).map(move |x| y * columns + x)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boxes above a piece are those its reach overlaps or touches, once each and in paint order:
    /// small and large ones, for a small reach, a large one and one past the edge.
    #[test]
    fn the_boxes_above_a_piece_come_in_paint_order() {
        // 40 × 40 boxes of 10 pt by rows, one over all of them, one without a box and one at (15, 15).
        let mut boxes: Vec<Option<Rect>> = (0..1600)
            .map(|i| {
                let (x, y) = (f64::from(i % 40) * 10.0, f64::from(i / 40) * 10.0);
                Some(Rect::new(x, y, x + 10.0, y + 10.0))
            })
            .collect();
        boxes.extend([Some(Rect::new(0.0, 0.0, 400.0, 400.0)), None, Some(Rect::new(14.0, 14.0, 16.0, 16.0))]);
        let grid = PieceBoxes::new(boxes.into_iter(), 0.0);
        let near = Some(Rect::new(12.0, 12.0, 25.0, 18.0));
        assert_eq!(grid.above(0, near), Some(vec![41, 42, 1600, 1602]));
        assert_eq!(grid.above(41, near), Some(vec![42, 1600, 1602]));
        assert_eq!(grid.above(1602, near), Some(vec![]));
        assert_eq!(grid.above(0, Some(Rect::new(395.0, -50.0, 450.0, 5.0))), Some(vec![39, 1600]));
        assert_eq!(grid.above(0, Some(Rect::new(500.0, 500.0, 510.0, 510.0))), Some(vec![]));
        assert_eq!(grid.above(1598, Some(Rect::new(0.0, 0.0, 400.0, 400.0))), Some(vec![1599, 1600, 1602]));
        assert_eq!(grid.above(1599, None), Some(vec![1600, 1602]));
    }

    /// Pieces without a box overlap nothing. An empty grid has no comparison budget.
    #[test]
    fn pieces_without_boxes_overlap_nothing() {
        let reach = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(PieceBoxes::new([None, None].into_iter(), 1.0).above(0, reach), Some(vec![]));
        assert_eq!(PieceBoxes::new(std::iter::empty(), 1.0).above(0, reach), None);
        // Boxes of one point, in a grid without width or height.
        let point = Some(Rect::new(5.0, 5.0, 5.0, 5.0));
        assert_eq!(PieceBoxes::new([point, point].into_iter(), 1.0).above(0, reach), Some(vec![1]));
    }

    /// Boxes grow by the margin, and those smaller than it by half of their own size only.
    #[test]
    fn the_margin_of_small_boxes_follows_their_size() {
        let row = |size: f64| {
            let boxes = (0..5).map(move |i| Some(Rect::new(f64::from(i) * size, 0.0, f64::from(i + 1) * size, size)));
            PieceBoxes::new(boxes, 2.0).above(0, Some(Rect::new(0.0, 0.0, size, size)))
        };
        assert_eq!(row(10.0), Some(vec![1]));
        assert_eq!(row(1.9), Some(vec![1]));
        assert_eq!(row(0.01), Some(vec![1]));
    }

    #[test]
    fn twice_through_512_overlapping_boxes_fits_the_budget() {
        let reach = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
        let count = 512;
        let grid = PieceBoxes::new(std::iter::repeat_n(reach, count), 0.0);
        for _ in 0..2 {
            for i in 0..count {
                assert_eq!(grid.above(i, reach).unwrap().len(), count - i - 1);
            }
        }
    }

    #[test]
    fn two_passes_over_a_stack_with_one_box_find_it_for_every_piece_below() {
        let reach = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
        let last = 1099;
        let grid = PieceBoxes::new(std::iter::repeat_n(None, last).chain([reach]), 0.0);
        for _ in 0..2 {
            for i in 0..last {
                assert_eq!(grid.above(i, reach), Some(vec![last]));
            }
        }
    }

    #[test]
    fn wide_reaches_across_a_narrow_column_fit_the_budget() {
        let count = 3000;
        let silhouettes: Vec<_> = (0..count)
            .map(|i| {
                let y = i as f64 * 0.2;
                Rect::new(100.0, y, 100.05, y + 0.05)
            })
            .collect();
        let grid = PieceBoxes::new(std::iter::repeat_n(None, count).chain(silhouettes.iter().copied().map(Some)), 0.0);
        for i in 0..count {
            let y = i as f64 * 0.2 + (i % 2) as f64 * 0.1;
            let reach = Rect::new(0.0, y, 200.0, y + 0.05);
            let above = grid.above(i, Some(reach)).unwrap();
            if i % 97 == 0 {
                let expected: Vec<_> = silhouettes
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| reach.x0 <= b.x1 && b.x0 <= reach.x1 && reach.y0 <= b.y1 && b.y0 <= reach.y1)
                    .map(|(j, _)| count + j)
                    .collect();
                assert_eq!(above, expected, "piece {i}");
            }
        }
    }

    /// The small cells of a strongly distorted image's mesh reach far into each other: here each box
    /// meets up to 168 of the 3,600.
    #[test]
    fn a_crowded_mesh_fits_the_budget() {
        let boxes: Vec<Rect> = (0..3600)
            .map(|i| {
                let (x, y) = (f64::from(i % 60) * 0.5, f64::from(i / 60) * 0.5);
                Rect::new(x, y, x + 3.0, y + 3.0)
            })
            .collect();
        let grid = PieceBoxes::new(boxes.iter().copied().map(Some), 0.0);
        for (i, b) in boxes.iter().enumerate() {
            let above = grid.above(i, Some(*b)).unwrap();
            if i % 97 == 0 {
                // The boxes are squares of one size: two meet when their corners are at most 3 apart both ways.
                let meets = |j: &usize| (boxes[*j].x0 - b.x0).abs() <= 3.0 && (boxes[*j].y0 - b.y0).abs() <= 3.0;
                assert_eq!(above, (i + 1..boxes.len()).filter(meets).collect::<Vec<_>>(), "piece {i}");
            }
        }
    }

    /// Boxes near a reach but outside it do not use up the budget of a lookup for the one that meets it.
    #[test]
    fn boxes_beside_the_reach_fit_the_budget() {
        let reach = Rect::new(0.0, 0.0, 1.0, 10.0);
        let count = 1100;
        let beside = std::iter::repeat_n(Some(Rect::new(5.0, 0.0, 15.0, 10.0)), count);
        let boxes = std::iter::repeat_n(None, count).chain(beside).chain([Some(Rect::new(39.0, 0.0, 40.0, 10.0)), Some(reach)]);
        let grid = PieceBoxes::new(boxes, 0.0);
        for i in 0..count {
            assert_eq!(grid.above(i, Some(reach)), Some(vec![2 * count + 1]), "piece {i}");
        }
    }

    #[test]
    fn a_lookup_that_uses_the_last_comparison_returns_its_result() {
        let reach = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
        let grid = PieceBoxes::new([reach, reach].into_iter(), 0.0);
        for _ in 0..2 * COMPARISONS_PER_BOX {
            assert_eq!(grid.above(0, reach), Some(vec![1]));
        }
        assert_eq!(grid.above(0, reach), None);
        // A reach past all the boxes needs no comparison.
        assert_eq!(grid.above(0, Some(Rect::new(11.0, 0.0, 20.0, 10.0))), Some(vec![]));
    }

    #[test]
    fn thousands_of_overlapping_boxes_exhaust_the_budget() {
        let reach = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
        let count = 4096;
        let grid = PieceBoxes::new(std::iter::repeat_n(reach, count), 0.0);
        let mut returned = 0;
        for i in 0..count {
            let Some(above) = grid.above(i, reach) else {
                assert!(returned > 0 && returned <= count * COMPARISONS_PER_BOX);
                assert_eq!(grid.above(count - 1, reach), None);
                return;
            };
            returned += above.len();
        }
        panic!("the comparison budget lasts through every lookup");
    }
}
