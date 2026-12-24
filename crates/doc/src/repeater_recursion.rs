//! Merge neighboring tiles with similar intensity into larger Repeater placements.

use crate::repeater::MAX_REPEATER_CELLS;
use crate::repeater_path::{covering_steps, whole_steps};
use kurbo::{Point, Rect};
use serde::{Deserialize, Serialize};

/// Layout settings for grouping neighboring samples by luminance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepeaterRecursion {
    pub min_size: f64,
    pub max_size: f64,
    pub tolerance: f64,
    pub sample_colors: bool,
}

impl Default for RepeaterRecursion {
    fn default() -> Self {
        Self { min_size: 4.0, max_size: 32.0, tolerance: 0.1, sample_colors: false }
    }
}

impl RepeaterRecursion {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn valid(&self) -> bool {
        (0.001..=1e6).contains(&self.min_size) && (self.min_size..=1e6).contains(&self.max_size) && (0.0..=1.0).contains(&self.tolerance)
    }

    pub(crate) fn spec(&self) -> RecursionSpec {
        RecursionSpec { min_size: self.min_size, max_size: self.max_size, tolerance: self.tolerance }
    }

    pub(crate) fn scale(&mut self, amount: f64) {
        self.min_size = (self.min_size * amount).clamp(0.001, 1e6);
        self.max_size = (self.max_size * amount).clamp(self.min_size, 1e6);
    }
}

#[derive(Clone, Copy)]
pub struct RecursionSpec {
    pub min_size: f64,
    pub max_size: f64,
    pub tolerance: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecursionTile {
    pub bounds: Rect,
    pub tone: f64,
}

/// Sample the smallest tiles first, then merge their siblings when the entire tone range
/// is within tolerance. Tones are normalized luminance values from dark (0) to light (1).
/// A request that exceeds the Repeater's work budget returns an empty layout.
pub fn recursion_tiles(bounds: Rect, spec: RecursionSpec, mut sample: impl FnMut(Point) -> f64) -> Vec<RecursionTile> {
    checked_recursion_tiles(bounds, spec, |point| Some(sample(point))).unwrap_or_default()
}

/// [`recursion_tiles`] with a sampler that returns `None` when its work allowance runs out;
/// the partition then stops sampling and returns `None`.
pub(crate) fn checked_recursion_tiles(bounds: Rect, spec: RecursionSpec, mut sample: impl FnMut(Point) -> Option<f64>) -> Option<Vec<RecursionTile>> {
    let size = bounds.size();
    if !(bounds.is_finite()
        && size.width.is_finite()
        && size.height.is_finite()
        && size.width > 0.0
        && size.height > 0.0
        && spec.min_size.is_finite()
        && spec.min_size > 0.0
        && spec.max_size.is_finite()
        && spec.max_size >= spec.min_size
        && spec.tolerance.is_finite())
    {
        return None;
    }
    let columns = (covering_steps(size.width / spec.max_size) as usize).max(1);
    let rows = (covering_steps(size.height / spec.max_size) as usize).max(1);
    // Rounded box edges can leave boxes empty, so each axis keeps only its boxes with positive
    // size, and only the leaf count below limits their product.
    if columns > MAX_REPEATER_CELLS || rows > MAX_REPEATER_CELLS {
        return None;
    }
    let column_boxes = axis_boxes(bounds.x0, bounds.x1, columns, spec.max_size);
    let row_boxes = axis_boxes(bounds.y0, bounds.y1, rows, spec.max_size);
    // A box splits along each axis on its own, so the partition samples the product of the two
    // axes' leaf counts. Count them with the partition's own coordinates before sampling.
    let column_leaves = axis_leaves(&column_boxes, spec.min_size);
    let row_leaves = axis_leaves(&row_boxes, spec.min_size);
    if column_leaves.saturating_mul(row_leaves) > MAX_REPEATER_CELLS {
        return None;
    }
    let tolerance = spec.tolerance.clamp(0.0, 1.0);
    let mut tiles = Vec::new();
    for &(y0, y1) in &row_boxes {
        for &(x0, x1) in &column_boxes {
            merge_tiles(Rect::new(x0, y0, x1, y1), spec.min_size, tolerance, &mut sample, &mut tiles)?;
        }
    }
    Some(tiles)
}

/// The edges of the `count` boxes along one axis that have positive size, in order.
fn axis_boxes(start: f64, end: f64, count: usize, step: f64) -> Vec<(f64, f64)> {
    (0..count).map(|index| box_edges(start, end, index, count, step)).filter(|(low, high)| high > low).collect()
}

/// The edges of box `index` of `count` `step`-sized boxes from `start`; the last box ends at `end`.
fn box_edges(start: f64, end: f64, index: usize, count: usize, step: f64) -> (f64, f64) {
    let low = (start + index as f64 * step).min(end);
    let high = if index + 1 == count { end } else { (start + (index + 1) as f64 * step).min(end) };
    (low, high)
}

/// The number of intervals the partition splits one axis into, counted with the same edges,
/// midpoints and split test as [`merge_tiles`]. Counting stops once it passes the work limit.
fn axis_leaves(boxes: &[(f64, f64)], min_size: f64) -> usize {
    let mut leaves = 0;
    for &(low, high) in boxes {
        interval_leaves(low, high, min_size, &mut leaves);
        if leaves > MAX_REPEATER_CELLS {
            break;
        }
    }
    leaves
}

/// Whether a side of `size` splits into two halves of at least `min_size`.
fn splits(size: f64, min_size: f64) -> bool {
    whole_steps(size * 0.5 / min_size) >= 1.0
}

fn interval_leaves(low: f64, high: f64, min_size: f64, leaves: &mut usize) {
    if *leaves > MAX_REPEATER_CELLS {
        return;
    }
    let size = high - low;
    let center = low + size * 0.5;
    if splits(size, min_size) && low < center && center < high {
        interval_leaves(low, center, min_size, leaves);
        interval_leaves(center, high, min_size, leaves);
    } else {
        *leaves += 1;
    }
}

#[derive(Clone, Copy)]
struct Tones {
    darkest: f64,
    lightest: f64,
    average: f64,
}

impl Tones {
    fn single(tone: f64) -> Self {
        let tone = if tone.is_finite() { tone.clamp(0.0, 1.0) } else { 1.0 };
        Self { darkest: tone, lightest: tone, average: tone }
    }
}

fn merge_tiles(
    bounds: Rect,
    min_size: f64,
    tolerance: f64,
    sample: &mut impl FnMut(Point) -> Option<f64>,
    tiles: &mut Vec<RecursionTile>,
) -> Option<Tones> {
    let size = bounds.size();
    let center = Point::new(bounds.x0 + size.width * 0.5, bounds.y0 + size.height * 0.5);
    let split_x = splits(size.width, min_size) && bounds.x0 < center.x && center.x < bounds.x1;
    let split_y = splits(size.height, min_size) && bounds.y0 < center.y && center.y < bounds.y1;
    let first_tile = tiles.len();
    let tones = if split_x || split_y {
        let horizontal = if split_x { &[bounds.x0, center.x, bounds.x1][..] } else { &[bounds.x0, bounds.x1][..] };
        let vertical = if split_y { &[bounds.y0, center.y, bounds.y1][..] } else { &[bounds.y0, bounds.y1][..] };
        let mut range = Tones { darkest: 1.0, lightest: 0.0, average: 0.0 };
        let children = ((horizontal.len() - 1) * (vertical.len() - 1)) as f64;
        for y in vertical.windows(2) {
            for x in horizontal.windows(2) {
                let tile = merge_tiles(Rect::new(x[0], y[0], x[1], y[1]), min_size, tolerance, sample, tiles)?;
                range.darkest = range.darkest.min(tile.darkest);
                range.lightest = range.lightest.max(tile.lightest);
                range.average += tile.average / children;
            }
        }
        range
    } else {
        Tones::single(sample(center)?)
    };
    if tones.lightest - tones.darkest <= tolerance {
        tiles.truncate(first_tile);
        tiles.push(RecursionTile { bounds, tone: tones.average });
    }
    Some(tones)
}

#[cfg(test)]
mod tests {
    use super::{RecursionSpec, RecursionTile, recursion_tiles};
    use kurbo::Rect;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 32.0, 32.0);
    const SPEC: RecursionSpec = RecursionSpec { min_size: 4.0, max_size: 32.0, tolerance: 0.1 };

    #[test]
    fn nonfinite_partition_bounds_do_not_sample() {
        let bounds = Rect::new(f64::INFINITY, 0.0, f64::INFINITY, 1.0);
        let tiles = recursion_tiles(bounds, SPEC, |_| panic!("invalid bounds must not sample"));
        assert!(tiles.is_empty());
    }

    #[test]
    fn partition_rounding_keeps_only_positive_tiles() {
        for width in [0.3, 0.30000000000000004, 0.30001] {
            let bounds = Rect::new(-width / 2.0, -width / 2.0, width / 2.0, width / 2.0);
            let spec = RecursionSpec { min_size: 0.1, max_size: 0.1, tolerance: 0.0 };
            let tiles = recursion_tiles(bounds, spec, |_| 0.5);
            assert!(!tiles.is_empty());
            assert!(tiles.iter().all(|tile| tile.bounds.width() > 0.0 && tile.bounds.height() > 0.0));
            assert!(tiles.iter().all(|tile| bounds.contains_rect(tile.bounds)));
            assert!((tiles.iter().map(|tile| tile.bounds.area()).sum::<f64>() - bounds.area()).abs() < 1e-14);
            if width == 0.30001 {
                assert!(tiles.iter().any(|tile| tile.bounds.width() < 0.0001), "retain narrow trailing tiles");
            }
        }
    }

    #[test]
    fn uniform_tone_merges_to_one_tile_per_maximum_box() {
        let bounds = Rect::new(-32.0, 0.0, 15.0, 32.0);
        let tiles = recursion_tiles(bounds, SPEC, |_| 0.25);
        assert_eq!(
            tiles,
            [
                RecursionTile { bounds: Rect::new(-32.0, 0.0, 0.0, 32.0), tone: 0.25 },
                RecursionTile { bounds: Rect::new(0.0, 0.0, 15.0, 32.0), tone: 0.25 }
            ]
        );
    }

    #[test]
    fn local_details_stay_small_and_preserve_total_area() {
        let tones = |point: kurbo::Point| if point.x < 4.0 && point.y < 4.0 { 0.0 } else { 1.0 };
        let tiles = recursion_tiles(BOUNDS, SPEC, tones);
        assert_eq!(tiles[0], RecursionTile { bounds: Rect::new(0.0, 0.0, 4.0, 4.0), tone: 0.0 });
        assert!(tiles.iter().any(|tile| tile.bounds.width() == 16.0));
        assert_eq!(tiles.iter().map(|tile| tile.bounds.area()).sum::<f64>(), BOUNDS.area());
        let merged = recursion_tiles(BOUNDS, RecursionSpec { tolerance: 1.0, ..SPEC }, tones);
        assert_eq!(merged, [RecursionTile { bounds: BOUNDS, tone: 63.0 / 64.0 }]);
    }

    #[test]
    fn rounding_error_in_the_bounds_keeps_the_number_of_tiles() {
        // Alternating tones keep all 4 pt tiles apart: 24 across and 16 down.
        for error in [-1e-12, 0.0, 1e-12] {
            let bounds = Rect::new(0.0, 0.0, 96.0 + error, 64.0 + error);
            let spec = RecursionSpec { tolerance: 0.0, ..SPEC };
            let tiles = recursion_tiles(bounds, spec, |point| f64::from(((point.x / 4.0).floor() + (point.y / 4.0).floor()) as i32 % 2));
            assert_eq!(tiles.len(), 24 * 16, "off by {error}");
        }
    }

    #[test]
    fn oversized_requests_do_not_call_the_sampler() {
        let bounds = Rect::new(0.0, 0.0, 100_000.0, 100_000.0);
        let mut calls = 0;
        let tiles = recursion_tiles(bounds, SPEC, |_| {
            calls += 1;
            0.0
        });
        assert!(tiles.is_empty());
        assert_eq!(calls, 0);
    }

    #[test]
    fn the_work_limit_counts_the_tiles_the_partition_visits() {
        // 133 full 3 pt columns split once and the 1 pt tail stays whole: 267 leaves a side.
        let bounds = Rect::new(0.0, 0.0, 400.0, 400.0);
        let spec = RecursionSpec { min_size: 1.0, max_size: 3.0, tolerance: 0.0 };
        let mut calls = 0;
        let tiles = recursion_tiles(bounds, spec, |point| {
            calls += 1;
            if (point.x + point.y) as i64 % 2 == 0 { 0.0 } else { 1.0 }
        });
        assert_eq!(calls, 267 * 267);
        assert!(!tiles.is_empty());
        assert!((tiles.iter().map(|tile| tile.bounds.area()).sum::<f64>() - bounds.area()).abs() < 1e-6);

        let wider = Rect::new(0.0, 0.0, 400.0, 1200.0);
        let mut calls = 0;
        assert!(
            recursion_tiles(wider, spec, |_| {
                calls += 1;
                0.0
            })
            .is_empty()
        );
        assert_eq!(calls, 0, "a partition past the limit does not sample");
    }

    #[test]
    fn empty_trailing_boxes_do_not_count_toward_the_work_limit() {
        // Nominally 11 by 9,091 boxes, but the rounded edges leave the eleventh column empty,
        // so the partition samples 10 by 9,091 tiles, within the limit.
        let (width, height, size) = (525.8507813422805, 478024.6527792, 52.58507813422804);
        let bounds = Rect::new(-width / 2.0, -height / 2.0, width / 2.0, height / 2.0);
        let spec = RecursionSpec { min_size: size, max_size: size, tolerance: 0.0 };
        let tiles = recursion_tiles(bounds, spec, |_| 0.5);
        assert!(!tiles.is_empty(), "a partition within the limit is laid out");
        assert!(tiles.iter().all(|tile| tile.bounds.width() > 0.0 && tile.bounds.height() > 0.0));
    }

    #[test]
    fn the_work_limit_counts_boxes_that_split_at_the_smallest_size() {
        // Half a 0.1 pt box misses the smallest size only by rounding, so every box splits and the
        // 100,000 boxes make 400,000 tiles.
        let bounds = Rect::new(0.0, 0.0, 100.0, 10.0);
        let spec = RecursionSpec { min_size: 0.05000000000000001, max_size: 0.1, tolerance: 0.0 };
        let mut calls = 0;
        let tiles = recursion_tiles(bounds, spec, |_| {
            calls += 1;
            0.0
        });
        assert!(tiles.is_empty());
        assert_eq!(calls, 0);
    }
}
