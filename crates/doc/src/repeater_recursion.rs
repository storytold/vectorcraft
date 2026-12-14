//! Merge neighboring tiles with similar intensity into larger Repeater placements.

use crate::repeater::MAX_REPEATER_CELLS;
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
pub fn recursion_tiles(bounds: Rect, spec: RecursionSpec, sample: impl FnMut(Point) -> f64) -> Vec<RecursionTile> {
    checked_recursion_tiles(bounds, spec, sample).unwrap_or_default()
}

pub(crate) fn checked_recursion_tiles(bounds: Rect, spec: RecursionSpec, mut sample: impl FnMut(Point) -> f64) -> Option<Vec<RecursionTile>> {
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
    // The trailing row and column can have a tile smaller than the requested minimum.
    let bound_columns = ((size.width / spec.min_size).ceil() as usize).max(1);
    let bound_rows = ((size.height / spec.min_size).ceil() as usize).max(1);
    if bound_columns.saturating_mul(bound_rows) > MAX_REPEATER_CELLS {
        return None;
    }
    let columns = ((size.width / spec.max_size).ceil() as usize).max(1);
    let rows = ((size.height / spec.max_size).ceil() as usize).max(1);
    let tolerance = spec.tolerance.clamp(0.0, 1.0);
    let mut tiles = Vec::new();
    for row in 0..rows {
        let y0 = (bounds.y0 + row as f64 * spec.max_size).min(bounds.y1);
        let y1 = if row + 1 == rows { bounds.y1 } else { (bounds.y0 + (row + 1) as f64 * spec.max_size).min(bounds.y1) };
        for column in 0..columns {
            let x0 = (bounds.x0 + column as f64 * spec.max_size).min(bounds.x1);
            let x1 = if column + 1 == columns { bounds.x1 } else { (bounds.x0 + (column + 1) as f64 * spec.max_size).min(bounds.x1) };
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            merge_tiles(Rect::new(x0, y0, x1, y1), spec.min_size, tolerance, &mut sample, &mut tiles);
        }
    }
    Some(tiles)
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

fn merge_tiles(bounds: Rect, min_size: f64, tolerance: f64, sample: &mut impl FnMut(Point) -> f64, tiles: &mut Vec<RecursionTile>) -> Tones {
    let size = bounds.size();
    let center = Point::new(bounds.x0 + size.width * 0.5, bounds.y0 + size.height * 0.5);
    let split_x = size.width * 0.5 >= min_size && bounds.x0 < center.x && center.x < bounds.x1;
    let split_y = size.height * 0.5 >= min_size && bounds.y0 < center.y && center.y < bounds.y1;
    let first_tile = tiles.len();
    let tones = if split_x || split_y {
        let horizontal = if split_x { &[bounds.x0, center.x, bounds.x1][..] } else { &[bounds.x0, bounds.x1][..] };
        let vertical = if split_y { &[bounds.y0, center.y, bounds.y1][..] } else { &[bounds.y0, bounds.y1][..] };
        let mut range = Tones { darkest: 1.0, lightest: 0.0, average: 0.0 };
        let children = ((horizontal.len() - 1) * (vertical.len() - 1)) as f64;
        for y in vertical.windows(2) {
            for x in horizontal.windows(2) {
                let tile = merge_tiles(Rect::new(x[0], y[0], x[1], y[1]), min_size, tolerance, sample, tiles);
                range.darkest = range.darkest.min(tile.darkest);
                range.lightest = range.lightest.max(tile.lightest);
                range.average += tile.average / children;
            }
        }
        range
    } else {
        Tones::single(sample(center))
    };
    if tones.lightest - tones.darkest <= tolerance {
        tiles.truncate(first_tile);
        tiles.push(RecursionTile { bounds, tone: tones.average });
    }
    tones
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
}
