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

/// How an outward ramp goes round the corners that point out of the shape. An inward ramp meets in
/// a sharp line at them either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContourCorners {
    /// The ramp is as far from the corner everywhere around it.
    #[default]
    Round,
    /// The ramp of each side runs on straight until the two meet in a point, up to
    /// [`ContourGradient::MITER_LIMIT`].
    Sharp,
}

impl ContourCorners {
    /// The names that commands take, as documents store them.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "round" => Some(Self::Round),
            "sharp" => Some(Self::Sharp),
            _ => None,
        }
    }

    fn is_round(&self) -> bool {
        *self == Self::Round
    }
}

/// Contour paint geometry. The last stop is this many points from the outline.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContourGradient {
    pub distance: f64,
    pub direction: ContourDirection,
    #[serde(default, skip_serializing_if = "ContourCorners::is_round")]
    pub corners: ContourCorners,
}

impl Default for ContourGradient {
    fn default() -> Self {
        Self { distance: 12.0, direction: ContourDirection::Inward, corners: ContourCorners::Round }
    }
}

impl ContourGradient {
    /// Maximum distance in document points, within the supported drawing coordinate range.
    pub const MAX_DISTANCE: f64 = 4_000_000.0;

    /// How many times its distance an outward ramp with sharp corners runs from a corner before it
    /// is cut off square. The sides of a corner of less than about 29 degrees meet farther away.
    pub const MITER_LIMIT: f64 = 4.0;

    /// A distance the model can use in document space.
    pub fn valid(self) -> bool {
        self.distance > 0.0 && self.distance <= Self::MAX_DISTANCE
    }

    /// Whether the paint grows past the outline and has sharp corners there.
    pub fn is_sharp(self) -> bool {
        self.corners == ContourCorners::Sharp && self.direction == ContourDirection::Outward && self.valid()
    }

    /// The farthest the paint can be from the outline, whatever its corners are.
    pub fn outset(self) -> f64 {
        if self.direction == ContourDirection::Inward || !self.valid() {
            return 0.0;
        }
        // The ends of the cut across a very sharp corner are up to a distance to each side of it.
        if self.is_sharp() { self.distance * Self::MITER_LIMIT.hypot(1.0) } else { self.distance }
    }

    /// Paint reach for a rectangle enclosing the contour.
    pub fn bounds(self, bounds: Rect) -> Rect {
        bounds.inflate(self.outset(), self.outset())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Files from before the setting open with round corners, and round corners are saved as those
    /// files are.
    #[test]
    fn only_sharp_corners_are_stored() {
        let stored = r#"{"distance":12.0,"direction":"outward"}"#;
        let round: ContourGradient = serde_json::from_str(stored).unwrap();
        assert_eq!(round.corners, ContourCorners::Round);
        assert_eq!(serde_json::to_string(&round).unwrap(), stored);
        let sharp = ContourGradient { corners: ContourCorners::Sharp, ..round };
        let stored = serde_json::to_string(&sharp).unwrap();
        assert!(stored.contains(r#""corners":"sharp""#), "{stored}");
        assert_eq!(serde_json::from_str::<ContourGradient>(&stored).unwrap(), sharp);
    }

    /// Only an outward gradient with sharp corners reaches past its distance.
    #[test]
    fn sharp_corners_reach_past_the_distance_only_outward() {
        let outset = |direction, corners| ContourGradient { distance: 10.0, direction, corners }.outset();
        assert_eq!(outset(ContourDirection::Outward, ContourCorners::Round), 10.0);
        assert!(outset(ContourDirection::Outward, ContourCorners::Sharp) > 40.0);
        assert_eq!(outset(ContourDirection::Inward, ContourCorners::Sharp), 0.0);
    }
}
