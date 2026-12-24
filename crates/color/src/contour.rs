//! Settings for contour gradients.

use kurbo::Rect;
use serde::{Deserialize, Serialize};

/// Whether the ramp runs from the outline toward the center or into the surrounding area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContourDirection {
    #[default]
    Inward,
    Outward,
}

/// Contour paint geometry. The last stop is this many points from the outline.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContourGradient {
    pub distance: f64,
    pub direction: ContourDirection,
}

impl Default for ContourGradient {
    fn default() -> Self {
        Self { distance: 12.0, direction: ContourDirection::Inward }
    }
}

impl ContourGradient {
    /// Maximum distance in document points, within the supported drawing coordinate range.
    pub const MAX_DISTANCE: f64 = 4_000_000.0;

    /// A distance the model can use in document space.
    pub fn valid(self) -> bool {
        self.distance > 0.0 && self.distance <= Self::MAX_DISTANCE
    }

    /// Paint reach for a rectangle enclosing the contour.
    pub fn bounds(self, bounds: Rect) -> Rect {
        if self.direction == ContourDirection::Outward && self.valid() { bounds.inflate(self.distance, self.distance) } else { bounds }
    }
}
