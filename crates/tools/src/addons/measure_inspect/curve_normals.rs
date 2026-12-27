use craft_geom::curvature::curvature_circle_with;
use craft_geom::kurbo::CubicBez;

use super::{CYAN, DIVISIONS_RANGE, ORANGE};
use crate::{Mods, Overlay};

/// Draw the finite radius from each sampled point to its center of curvature: with Shift, `divisions` + 1 points of
/// `curve`, and with Alt, the point at `hover_t`.
pub(super) fn draw(out: &mut Vec<Overlay>, curve: CubicBez, hover_t: f64, mods: Mods, divisions: u32) {
    let mut normal = |t, color| {
        if let Ok(circle) = curvature_circle_with(curve, t, false, false)
            && circle.at.is_finite()
            && circle.center.is_finite()
            && circle.at != circle.center
        {
            out.push(Overlay::Line { a: circle.at, b: circle.center, color, dashed: false });
        }
    };
    if mods.shift {
        let divisions = divisions.clamp(DIVISIONS_RANGE.0, DIVISIONS_RANGE.1);
        for step in 0..=divisions {
            normal(f64::from(step) / f64::from(divisions), ORANGE);
        }
    }
    if mods.alt {
        normal(hover_t, CYAN);
    }
}
