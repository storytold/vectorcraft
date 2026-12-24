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

    /// Proposes placements in `bounds` and passes each to `keep`, which places it with
    /// `Some(true)`, rejects it with `Some(false)` or stops the layout with `None`. A candidate
    /// that the minimum separation rejects reaches `keep` as `None`, so its attempt can be
    /// charged. Only placed candidates count toward the scatter count. Returns `None` when `keep`
    /// stopped the layout.
    pub(super) fn visit(
        &self,
        geometry: RepeaterGeometry,
        bounds: Rect,
        footprint: f64,
        mut keep: impl FnMut(Option<PathPlacement>) -> Option<bool>,
    ) -> Option<()> {
        let sequence = match geometry {
            RepeaterGeometry::Random => ScatterSequence::Random,
            RepeaterGeometry::Dispersed => ScatterSequence::Dispersed,
            RepeaterGeometry::Halton => ScatterSequence::Halton { base_x: self.base_x, base_y: self.base_y },
            RepeaterGeometry::Hammersley => ScatterSequence::Hammersley,
            RepeaterGeometry::Scattered => ScatterSequence::Scattered,
            _ => return Some(()),
        };
        let minimum_separation =
            if sequence == ScatterSequence::Scattered { self.minimum_separation.max(footprint) } else { self.minimum_separation };
        let spec = ScatterSpec { sequence, seed: u64::from(self.seed), count: self.count as usize, minimum_separation };
        scatter_positions(bounds, spec, |at| keep(at.map(|at| PathPlacement { at, angle: 0.0 }))).map(|_| ())
    }
}

fn coprime(mut a: u32, mut b: u32) -> bool {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a == 1
}
