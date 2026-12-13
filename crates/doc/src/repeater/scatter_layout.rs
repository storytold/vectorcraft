//! Options for the Repeater's seeded point layouts.

use craft_geom::Rect;
use serde::{Deserialize, Serialize};

use crate::repeater_path::PathPlacement;
use crate::repeater_scatter::{ScatterSequence, ScatterSpec, scatter_positions};

use super::{MAX_REPEATER_CELLS, RepeaterGeometry};

/// The candidate count, distance, and seed for a scatter layout. Halton also uses the two bases.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepeaterScatter {
    pub count: u32,
    pub minimum_separation: f64,
    pub seed: u32,
    pub base_x: u32,
    pub base_y: u32,
}

impl Default for RepeaterScatter {
    fn default() -> Self {
        Self { count: 128, minimum_separation: 0.0, seed: 0, base_x: 2, base_y: 3 }
    }
}

impl RepeaterScatter {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn valid(&self) -> bool {
        (1..=MAX_REPEATER_CELLS).contains(&(self.count as usize))
            && (0.0..=1e6).contains(&self.minimum_separation)
            && (2..=257).contains(&self.base_x)
            && (2..=257).contains(&self.base_y)
            && self.base_x != self.base_y
            && coprime(self.base_x, self.base_y)
    }

    pub(super) fn placements(&self, geometry: RepeaterGeometry, bounds: Rect, footprint: f64) -> Vec<PathPlacement> {
        let sequence = match geometry {
            RepeaterGeometry::Random => ScatterSequence::Random,
            RepeaterGeometry::Dispersed => ScatterSequence::Dispersed,
            RepeaterGeometry::Halton => ScatterSequence::Halton { base_x: self.base_x, base_y: self.base_y },
            RepeaterGeometry::Hammersley => ScatterSequence::Hammersley,
            RepeaterGeometry::Scattered => ScatterSequence::Scattered,
            _ => return vec![],
        };
        let minimum_separation =
            if sequence == ScatterSequence::Scattered { self.minimum_separation.max(footprint) } else { self.minimum_separation };
        let spec = ScatterSpec { sequence, seed: u64::from(self.seed), count: self.count as usize, minimum_separation };
        scatter_positions(bounds, spec).into_iter().map(|at| PathPlacement { at, angle: 0.0 }).collect()
    }
}

fn coprime(mut a: u32, mut b: u32) -> bool {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a == 1
}
