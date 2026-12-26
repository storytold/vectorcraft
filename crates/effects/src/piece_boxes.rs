//! The boxes of the pieces of a mesh-warped image, looked up by place.

use std::cell::Cell;

use craft_geom::Rect;

/// The most grid cells a box is listed in or looked up through. A larger one is compared directly.
const MAX_CELLS: usize = 64;

/// The comparison budget per box. Two passes over 512 fully overlapping boxes compare at most
/// 511 candidates per box on average. In a regular mesh, a reach covers a few cells with a few candidates each.
const COMPARISONS_PER_BOX: usize = 512;

/// The outline boxes of pieces in paint order, in a grid: a mesh can have tens of thousands of pieces,
/// and each overlaps a few neighbors.
pub struct PieceBoxes {
    boxes: Vec<Option<Rect>>,
    /// The box of all the boxes, cut into `side` × `side` cells.
    area: Rect,
    side: usize,
    /// The indices of the boxes that reach each cell, by rows.
    cells: Vec<Vec<usize>>,
    /// The indices of the boxes that reach more than [`MAX_CELLS`] cells.
    large: Vec<usize>,
    remaining: Cell<usize>,
}

impl PieceBoxes {
    /// The grid of `boxes`, each grown on every side by `margin`, or by half of its own size when that is
    /// less, so that the boxes of a small mesh still meet only their neighbors. A piece without a box
    /// overlaps nothing.
    pub fn new(boxes: impl Iterator<Item = Option<Rect>>, margin: f64) -> Self {
        let boxes: Vec<Option<Rect>> = boxes.map(|b| b.map(|b| b.inflate(margin.min(b.width() / 2.0), margin.min(b.height() / 2.0)))).collect();
        let area = boxes.iter().flatten().copied().reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        let side = boxes.len().isqrt().clamp(1, 256);
        let remaining = Cell::new(boxes.len().saturating_mul(COMPARISONS_PER_BOX));
        let mut grid = PieceBoxes { boxes, area, side, cells: vec![vec![]; side * side], large: vec![], remaining };
        for (i, b) in grid.boxes.iter().enumerate() {
            let Some(b) = b else { continue };
            match cells_of(grid.area, side, *b) {
                Some(cells) => cells.into_iter().for_each(|cell| grid.cells[cell].push(i)),
                None => grid.large.push(i),
            }
        }
        grid
    }

    /// The pieces above piece `below` whose boxes overlap or touch `reach`, in paint order.
    /// An absent reach covers every box. A lookup uses the smaller candidate list from the grid or
    /// the boxes above the piece. Returns `None` when the comparison budget is empty or cannot cover the lookup.
    pub fn above(&self, below: usize, reach: Option<Rect>) -> Option<Vec<usize>> {
        let remaining = self.remaining.get();
        if remaining == 0 {
            return None;
        }
        let later = below.saturating_add(1)..self.boxes.len();
        let grid = reach.and_then(|reach| cells_of(self.area, self.side, reach)).and_then(|cells| {
            let count = cells.iter().map(|&cell| self.cells[cell].len()).sum::<usize>() + self.large.len();
            (count < later.len()).then_some((cells, count))
        });
        let count = grid.as_ref().map_or(later.len(), |(_, count)| *count);
        self.remaining.set(remaining.saturating_sub(count));
        if count > remaining {
            return None;
        }

        let meets =
            |i: usize| i > below && self.boxes[i].is_some_and(|b| reach.is_none_or(|a| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1));
        let Some((cells, _)) = grid else {
            return Some(later.filter(|&i| meets(i)).collect());
        };
        let mut found: Vec<usize> = cells.iter().flat_map(|&cell| &self.cells[cell]).chain(&self.large).copied().filter(|&i| meets(i)).collect();
        found.sort_unstable();
        found.dedup();
        Some(found)
    }
}

/// The cells of `area`, cut into `side` × `side`, that `b` reaches, those at the edge for a part outside.
/// `None` when they are more than [`MAX_CELLS`].
fn cells_of(area: Rect, side: usize, b: Rect) -> Option<Vec<usize>> {
    let along = |v: f64, start: f64, size: f64| (((v - start) / size * side as f64) as usize).min(side - 1);
    let (x0, x1) = (along(b.x0, area.x0, area.width()), along(b.x1, area.x0, area.width()));
    let (y0, y1) = (along(b.y0, area.y0, area.height()), along(b.y1, area.y0, area.height()));
    if (x1 + 1).saturating_sub(x0) * (y1 + 1).saturating_sub(y0) > MAX_CELLS {
        return None;
    }
    Some((y0..=y1).flat_map(|y| (x0..=x1).map(move |x| y * side + x)).collect())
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
    fn a_lookup_that_uses_the_last_comparison_returns_its_result() {
        let reach = Some(Rect::new(0.0, 0.0, 10.0, 10.0));
        let grid = PieceBoxes::new([reach, reach].into_iter(), 0.0);
        for _ in 0..2 * COMPARISONS_PER_BOX {
            assert_eq!(grid.above(0, reach), Some(vec![1]));
        }
        assert_eq!(grid.above(0, reach), None);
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
