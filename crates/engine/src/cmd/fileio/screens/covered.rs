//! The area that rectangles cover together.

use craft_geom::Rect;

/// The area that `rects` cover together: where some overlap, it counts once. It takes n log n steps for n of them.
pub(super) fn covered_area(rects: &[Rect]) -> f64 {
    let rects = || rects.iter().filter(|r| r.x1 > r.x0 && r.y1 > r.y0);
    let mut ys: Vec<f64> = rects().flat_map(|r| [r.y0, r.y1]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup();
    let row = |y: f64| ys.partition_point(|edge| *edge < y);
    let mut sides: Vec<(f64, Side)> = rects()
        .flat_map(|r| {
            let (from, to) = (row(r.y0), row(r.y1));
            [(r.x0, Side { from, to, opens: true }), (r.x1, Side { from, to, opens: false })]
        })
        .collect();
    sides.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rows = Rows { count: vec![0; ys.len() * 4], length: vec![0.0; ys.len() * 4], ys: &ys };
    let (mut area, mut last) = (0.0, 0.0);
    for (x, side) in sides {
        // Before the first side nothing is covered.
        area += rows.length[1] * (x - last);
        rows.mark(1, (0, ys.len() - 1), side);
        last = x;
    }
    area
}

/// The left or right side of a rectangle, from edge `from` to edge `to` of [`Rows::ys`].
#[derive(Clone, Copy)]
struct Side {
    from: usize,
    to: usize,
    opens: bool,
}

/// The rows between the edges `ys`, as a segment tree: node 1 has all of them, and node n's halves are 2n and 2n + 1.
struct Rows<'a> {
    ys: &'a [f64],
    /// How many open rectangles cover all rows of a node, without those counted at a node above it.
    count: Vec<u32>,
    /// The height that is covered in a node.
    length: Vec<f64>,
}

impl Rows<'_> {
    /// Opens or closes `side` in `node`, whose rows are between edges `lo` and `hi`.
    fn mark(&mut self, node: usize, (lo, hi): (usize, usize), side: Side) {
        if side.to <= lo || hi <= side.from {
            return;
        }
        if side.from <= lo && hi <= side.to {
            if side.opens {
                self.count[node] += 1;
            } else {
                self.count[node] -= 1;
            }
        } else {
            let mid = usize::midpoint(lo, hi);
            self.mark(node * 2, (lo, mid), side);
            self.mark(node * 2 + 1, (mid, hi), side);
        }
        self.length[node] = if self.count[node] > 0 {
            self.ys[hi] - self.ys[lo]
        } else if hi - lo == 1 {
            0.0
        } else {
            self.length[node * 2] + self.length[node * 2 + 1]
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{Rect, covered_area};

    #[test]
    fn overlaps_count_once_and_gaps_do_not_count() {
        assert_eq!(covered_area(&[]), 0.0);
        let corners = [Rect::new(0.0, 0.0, 1.0, 1.0), Rect::new(37.0, 27.0, 38.0, 28.0)];
        assert_eq!(covered_area(&corners), 2.0);
        let square = Rect::new(-10.0, -10.0, 10.0, 10.0);
        assert_eq!(covered_area(&[square, square, Rect::new(0.0, 0.0, 20.0, 20.0)]), 700.0);
        let flipped = Rect::new(12.0, 0.0, 11.0, 5.0);
        assert_eq!(covered_area(&[square, Rect::new(5.0, 5.0, 5.0, 9.0), flipped]), 400.0, "without an area");
    }

    /// Against a count of the unit cells that some rectangle covers.
    #[test]
    fn it_is_the_number_of_covered_cells() {
        let mut state = 7_u32;
        let mut next = |below: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % below
        };
        for count in 1..60 {
            let rects: Vec<Rect> = (0..count)
                .map(|_| {
                    let (x, y) = (f64::from(next(20)), f64::from(next(20)));
                    Rect::new(x, y, x + f64::from(next(8)), y + f64::from(next(8)))
                })
                .collect();
            let covered = |x: u32, y: u32| {
                let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                rects.iter().any(|r| r.x0 < x && x < r.x1 && r.y0 < y && y < r.y1)
            };
            let cells = (0..30).flat_map(|x| (0..30).map(move |y| (x, y))).filter(|(x, y)| covered(*x, *y)).count();
            assert_eq!(covered_area(&rects), cells as f64, "{rects:?}");
        }
    }
}
