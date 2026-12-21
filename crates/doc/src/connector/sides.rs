//! The axis directions a connector's ends face, for choosing the side an automatic port uses.

use craft_geom::Vec2;

/// How far a route runs straight out of a side before it may turn, in document units, when estimating its length.
pub(super) const LEAD: f64 = 12.0;
/// Length a route may grow to save one corner.
pub(super) const BEND_COST: f64 = 24.0;
/// Radius of a rounded elbow's corners, in document units, where the legs are long enough for it.
pub(super) const CORNER_RADIUS: f64 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Heading {
    East,
    South,
    West,
    North,
}

impl Heading {
    /// The axis direction nearest to `v`. A port with no direction, such as a center, has none.
    pub(super) fn of(v: Vec2) -> Option<Self> {
        if !v.is_finite() || v == Vec2::ZERO {
            return None;
        }
        Some(if v.x.abs() >= v.y.abs() {
            if v.x > 0.0 { Self::East } else { Self::West }
        } else if v.y > 0.0 {
            Self::South
        } else {
            Self::North
        })
    }

    pub(super) fn vec(self) -> Vec2 {
        match self {
            Self::East => Vec2::new(1.0, 0.0),
            Self::South => Vec2::new(0.0, 1.0),
            Self::West => Vec2::new(-1.0, 0.0),
            Self::North => Vec2::new(0.0, -1.0),
        }
    }

    pub(super) fn opposite(self) -> Self {
        match self {
            Self::East => Self::West,
            Self::South => Self::North,
            Self::West => Self::East,
            Self::North => Self::South,
        }
    }

    pub(super) fn is_horizontal(self) -> bool {
        matches!(self, Self::East | Self::West)
    }
}
