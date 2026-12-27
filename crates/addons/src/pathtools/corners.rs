//! The corners of paths that a corner command names.

use serde_json::Value;
use vectorcraft_doc::LiveCorners;
use vectorcraft_engine_base::Result;
use vectorcraft_engine_base::params::{bad, number_or};

/// Which of the chosen anchors `cornerSet` takes, by their number along the path's uncut outline
/// (the first anchor is number 1).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Every {
    All,
    /// The 1st, 3rd, 5th… anchors: indices 0, 2, 4….
    Odd,
    /// The 2nd, 4th, 6th… anchors: indices 1, 3, 5….
    Even,
}

impl Every {
    /// The `every` of `p` (default: all).
    pub fn of(p: &Value, cmd: &str) -> Result<Self> {
        match p.get("every").filter(|v| !v.is_null()) {
            None => Ok(Self::All),
            Some(v) => match v.as_str() {
                Some("all") => Ok(Self::All),
                Some("odd") => Ok(Self::Odd),
                Some("even") => Ok(Self::Even),
                _ => Err(bad(cmd, format!("`every` must be \"all\", \"odd\" or \"even\", not {v}"))),
            },
        }
    }

    /// Does it take the anchor at `index`? Anchors that take no corner still count.
    pub fn takes(self, index: usize) -> bool {
        match self {
            Self::All => true,
            Self::Odd => index.is_multiple_of(2),
            Self::Even => !index.is_multiple_of(2),
        }
    }

    /// Where the corners it takes are, for an error: "" for all of them.
    fn at(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Odd => " at an odd-numbered anchor (the 1st, 3rd, 5th…)",
            Self::Even => " at an even-numbered anchor (the 2nd, 4th, 6th…)",
        }
    }
}

/// How far (degrees) past the ends of the angle range a corner's angle may be, so that a typed 90
/// takes a rectangle's corners whatever the rounding.
const ANGLE_SLACK: f64 = 1e-6;
/// The error when no anchor named is a corner at all.
pub const NO_CORNER: &str = "choose anchors where two sides meet at an angle: only those take a corner";

/// Which of the chosen corners `cornerSet` takes: by their number (`every`) and by the angle their
/// sides meet at (`minAngle`..`maxAngle`, degrees).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    every: Every,
    min_angle: f64,
    max_angle: f64,
}

impl Pick {
    /// Every chosen corner.
    pub const ALL: Self = Self { every: Every::All, min_angle: 0.0, max_angle: 180.0 };

    /// The `every`, `minAngle` and `maxAngle` of `p`.
    pub fn of(p: &Value, cmd: &str) -> Result<Self> {
        let every = Every::of(p, cmd)?;
        let angle = |key: &str, default: f64| -> Result<f64> {
            let a = number_or(p, key, default, cmd)?;
            if !(a.is_finite() && (0.0..=180.0).contains(&a)) {
                return Err(bad(cmd, format!("`{key}` must be from 0 to 180 degrees, not {a}")));
            }
            Ok(a)
        };
        let (min_angle, max_angle) = (angle("minAngle", 0.0)?, angle("maxAngle", 180.0)?);
        if min_angle > max_angle {
            return Err(bad(cmd, format!("`minAngle` ({min_angle}°) can't be more than `maxAngle` ({max_angle}°)")));
        }
        Ok(Self { every, min_angle, max_angle })
    }

    /// Does it take corner `index` of `lc`?
    pub fn takes(&self, lc: &LiveCorners, index: usize) -> bool {
        self.every.takes(index)
            && lc.corner(index).is_some_and(|c| (self.min_angle - ANGLE_SLACK..=self.max_angle + ANGLE_SLACK).contains(&c.angle_deg()))
    }

    /// The error when it takes none of the chosen corners.
    pub fn none(&self) -> String {
        let at = self.every.at();
        if self.min_angle > 0.0 || self.max_angle < 180.0 {
            format!("none of the chosen corners{at} has an angle from {}° to {}°", self.min_angle, self.max_angle)
        } else if at.is_empty() {
            NO_CORNER.into()
        } else {
            format!("none of the chosen corners is{at}")
        }
    }
}
