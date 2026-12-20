//! Seeded point distributions for scatter-based Repeaters.

use crate::repeater::MAX_REPEATER_CELLS;
use craft_geom::{Point, Rect};
use std::collections::HashMap;

const MAX_CANDIDATES: usize = 4 * MAX_REPEATER_CELLS;
const UNIT_53: f64 = 1.0 / ((1u64 << 53) as f64);

/// The sequence that proposes centers in the layout's bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScatterSequence {
    /// Independently generated points with a uniform distribution.
    Random,
    /// The two-dimensional Sobol sequence.
    Dispersed,
    /// A low-discrepancy sequence with configurable bases of at least two.
    Halton { base_x: u32, base_y: u32 },
    /// A finite Hammersley sequence with one stratified axis.
    Hammersley,
    /// Random candidates for a collision-filtered placement.
    Scattered,
}

/// What a scatter layout asks its point generator for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScatterSpec {
    pub sequence: ScatterSequence,
    pub seed: u64,
    pub count: usize,
    /// Minimum center-to-center distance in document points. Zero accepts every candidate.
    pub minimum_separation: f64,
}

/// Generates centers in `bounds`, in candidate order. The same bounds, options and seed always
/// give the same points. `keep` judges each candidate that clears the separation, passed as
/// `Some(point)`: `Some(true)` places it, `Some(false)` rejects it without reserving its space,
/// and `None` stops the layout and returns `None`. A candidate that the separation rejects is
/// passed as `None`, so that `keep` can charge the attempt or stop the layout; it is never
/// placed. Only placed candidates count toward the requested number. A crowded layout may place
/// fewer than requested, since it never relaxes the separation or exceeds the Repeater candidate
/// budget.
pub fn scatter_positions(bounds: Rect, spec: ScatterSpec, mut keep: impl FnMut(Option<Point>) -> Option<bool>) -> Option<Vec<Point>> {
    let width = bounds.width();
    let height = bounds.height();
    if ![bounds.x0, bounds.y0, bounds.x1, bounds.y1, width, height, spec.minimum_separation].iter().all(|v| v.is_finite())
        || width <= 0.0
        || height <= 0.0
        || spec.minimum_separation < 0.0
        || matches!(spec.sequence, ScatterSequence::Halton { base_x, base_y } if base_x < 2 || base_y < 2)
    {
        return Some(Vec::new());
    }
    let count = spec.count.min(MAX_REPEATER_CELLS);
    let sequence_seed = if spec.sequence == ScatterSequence::Scattered { spec.seed ^ 0x6a09_e667_f3bc_c909 } else { spec.seed };
    let mut random = RandomState(sequence_seed);
    let shift = [random.unit(), random.unit()];
    let mut placed = Vec::with_capacity(count);
    let mut neighbors = (spec.minimum_separation > 0.0).then(|| Neighbors {
        // Keep the grid coordinates representable even in a large document with a tiny separation.
        cell: spec.minimum_separation.max(width.max(height) / (1u64 << 32) as f64),
        separation: spec.minimum_separation,
        origin: Point::new(bounds.x0, bounds.y0),
        buckets: HashMap::new(),
    });
    // Rejected candidates, by the separation or by `keep`, do not count toward the requested
    // number, so the attempts have their own cap.
    let attempts = count.saturating_mul(24).min(MAX_CANDIDATES);
    for i in 0..attempts {
        if placed.len() == count {
            break;
        }
        let [x, y] = candidate(spec.sequence, i, count, shift, &mut random);
        let point = Point::new((bounds.x0 + x * width).min(bounds.x1), (bounds.y0 + y * height).min(bounds.y1));
        if neighbors.as_ref().is_some_and(|grid| !grid.clear(point)) {
            keep(None)?;
            continue;
        }
        if !keep(Some(point))? {
            continue;
        }
        if let Some(grid) = neighbors.as_mut() {
            grid.insert(point);
        }
        placed.push(point);
    }
    Some(placed)
}

fn candidate(sequence: ScatterSequence, index: usize, count: usize, shift: [f64; 2], random: &mut RandomState) -> [f64; 2] {
    let n = index as u64 + 1;
    let [x, y] = match sequence {
        ScatterSequence::Random | ScatterSequence::Scattered => return [random.unit(), random.unit()],
        ScatterSequence::Dispersed => sobol(n),
        ScatterSequence::Halton { base_x, base_y } => [radical_inverse(n, base_x), radical_inverse(n, base_y)],
        ScatterSequence::Hammersley => {
            // After one finite set, rotate the next set's stratified axis before trying to fill
            // holes left by collision filtering.
            let stratum = (index % count) as f64 + 0.5;
            [stratum / count as f64 + radical_inverse((index / count) as u64, 2), radical_inverse(n, 2)]
        }
    };
    [(x + shift[0]).fract(), (y + shift[1]).fract()]
}

fn radical_inverse(mut n: u64, base: u32) -> f64 {
    let inv = 1.0 / f64::from(base);
    let base = u64::from(base);
    let mut weight = inv;
    let mut out = 0.0;
    while n != 0 {
        out += (n % base) as f64 * weight;
        n /= base;
        weight *= inv;
    }
    out
}

fn sobol(n: u64) -> [f64; 2] {
    let mut gray = n ^ (n >> 1);
    let mut first = 1u64 << 63;
    let mut second = first;
    let mut x = 0;
    let mut y = 0;
    while gray != 0 {
        if gray & 1 != 0 {
            x ^= first;
            y ^= second;
        }
        gray >>= 1;
        first >>= 1;
        // The second dimension uses the primitive polynomial x + 1.
        second ^= second >> 1;
    }
    [(x >> 11) as f64 * UNIT_53, (y >> 11) as f64 * UNIT_53]
}

/// A local SplitMix64 stream. Its state is independent of document or thread RNGs.
struct RandomState(u64);

impl RandomState {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 * UNIT_53
    }
}

struct Neighbors {
    cell: f64,
    separation: f64,
    origin: Point,
    buckets: HashMap<(i64, i64), Vec<Point>>,
}

impl Neighbors {
    fn bucket(&self, point: Point) -> (i64, i64) {
        let delta = point - self.origin;
        ((delta.x / self.cell).floor() as i64, (delta.y / self.cell).floor() as i64)
    }

    /// Whether `point` keeps the separation from every placed point.
    fn clear(&self, point: Point) -> bool {
        let (x, y) = self.bucket(point);
        (x - 1..=x + 1).all(|i| {
            (y - 1..=y + 1).all(|j| {
                !self.buckets.get(&(i, j)).is_some_and(|bucket| bucket.iter().any(|other| ((point - *other) / self.separation).hypot() < 1.0))
            })
        })
    }

    fn insert(&mut self, point: Point) {
        let key = self.bucket(point);
        self.buckets.entry(key).or_default().push(point);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEQUENCES: [ScatterSequence; 5] = [
        ScatterSequence::Random,
        ScatterSequence::Dispersed,
        ScatterSequence::Halton { base_x: 2, base_y: 3 },
        ScatterSequence::Hammersley,
        ScatterSequence::Scattered,
    ];

    /// The centers placed when every candidate is kept.
    fn positions(bounds: Rect, spec: ScatterSpec) -> Vec<Point> {
        scatter_positions(bounds, spec, |_| Some(true)).unwrap_or_default()
    }

    #[test]
    fn each_layout_repeatably_places_the_requested_points_inside_the_bounds() {
        let bounds = Rect::new(20.0, -35.0, 140.0, 65.0);
        for sequence in SEQUENCES {
            let spec = ScatterSpec { sequence, seed: 31, count: 64, minimum_separation: 0.0 };
            let first = positions(bounds, spec);
            assert_eq!(first.len(), spec.count);
            assert_eq!(first, positions(bounds, spec));
            assert_ne!(first, positions(bounds, ScatterSpec { seed: 39, ..spec }));
            assert!(first.iter().all(|point| bounds.x0 <= point.x && point.x <= bounds.x1 && bounds.y0 <= point.y && point.y <= bounds.y1));
        }
    }

    #[test]
    fn collision_filter_never_relaxes_separation_to_satisfy_the_count() {
        let bounds = Rect::new(-10.0, -10.0, 10.0, 10.0);
        let spec = ScatterSpec { sequence: ScatterSequence::Scattered, seed: 5, count: 200, minimum_separation: 2.0 };
        let placed = positions(bounds, spec);
        assert!(placed.len() > 1 && placed.len() < spec.count);
        for (i, point) in placed.iter().enumerate() {
            assert!(placed[i + 1..].iter().all(|other| point.distance(*other) >= spec.minimum_separation));
        }
    }

    #[test]
    fn rejected_candidates_neither_count_nor_reserve_space() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        // Only the lower-left triangle is eligible.
        let inside = |point: Point| point.x + point.y <= 100.0;
        for sequence in SEQUENCES {
            for minimum_separation in [0.0, 1.0] {
                let spec = ScatterSpec { sequence, seed: 1, count: 20, minimum_separation };
                let mut judged = vec![];
                let placed = scatter_positions(bounds, spec, |point| {
                    let Some(point) = point else { return Some(false) };
                    judged.push(point);
                    Some(inside(point))
                })
                .unwrap_or_default();
                assert_eq!(placed.len(), spec.count, "{sequence:?} keeps searching after a rejected candidate");
                assert!(placed.iter().all(|point| inside(*point)), "{sequence:?}");
                assert!(judged.iter().any(|point| !inside(*point)), "{sequence:?} judged a candidate outside the triangle");
            }
            // With a separation wider than the bounds only one point fits, so a rejected first
            // candidate that reserved its space would leave no room for the second.
            let spec = ScatterSpec { sequence, seed: 1, count: 1, minimum_separation: 500.0 };
            let mut first = true;
            let placed = scatter_positions(bounds, spec, |_| Some(!std::mem::replace(&mut first, false))).unwrap_or_default();
            assert_eq!(placed.len(), 1, "{sequence:?} places a point after rejecting the first");
        }
        let spec = ScatterSpec { sequence: ScatterSequence::Random, seed: 1, count: 5, minimum_separation: 0.0 };
        assert_eq!(scatter_positions(bounds, spec, |_| None), None);
        assert_eq!(scatter_positions(bounds, spec, |_| Some(false)), Some(vec![]));
    }

    #[test]
    fn candidates_the_separation_rejects_still_reach_keep() {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        // Only one point fits, so every later candidate is crowded out.
        let spec = ScatterSpec { sequence: ScatterSequence::Scattered, seed: 1, count: 50, minimum_separation: 500.0 };
        let mut crowded = 0;
        let placed = scatter_positions(bounds, spec, |point| {
            crowded += usize::from(point.is_none());
            Some(point.is_some())
        });
        assert_eq!(placed.map(|p| p.len()), Some(1));
        assert_eq!(crowded, 50 * 24 - 1, "each crowded attempt is passed on");
        // Stopping on a crowded attempt stops the layout.
        assert_eq!(scatter_positions(bounds, spec, |point| point.map(|_| true)), None);
    }

    #[test]
    fn hammersley_covers_each_stratum_with_one_point() {
        let bounds = Rect::new(0.0, 0.0, 1.0, 1.0);
        let count = 16;
        let spec = ScatterSpec { sequence: ScatterSequence::Hammersley, seed: 5, count, minimum_separation: 0.0 };
        let mut strata: Vec<_> = positions(bounds, spec).iter().map(|p| (p.x * count as f64).floor() as usize).collect();
        strata.sort_unstable();
        assert_eq!(strata, (0..count).collect::<Vec<_>>());
    }
}
