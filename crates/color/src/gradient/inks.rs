//! Gradients drawn on ink planes, for output that mixes display colors.

use super::spot::mix_stops_within;
use super::{Gradient, MidpointCurve, PERCEPTUAL_DEPTH};
use crate::Color;

impl Gradient {
    /// The gradient as the ink planes of a CMYK document draw it, for output that mixes display colors:
    /// each stop and midpoint separated into CMYK by `inks` ([`Self::in_inks`]), and stops added where
    /// the inks between two of them don't show as a straight mix of display colors. A straight mix
    /// between the stops of the result stays within about half a color level of the inks. Every stop is CMYK
    /// and unlinked, and no midpoint is off center.
    pub fn with_ink_curves(&self, inks: impl Fn(&Color) -> [f32; 4]) -> Gradient {
        let mut drawn = self.in_inks(&inks).unwrap_or_else(|| {
            let inked = self.with_ink_midpoints();
            inked.as_ref().unwrap_or(self).as_classic_curve()
        });
        // A gradient of grays or of CMYK colors alone mixes as inks already, and shows in them.
        for s in &mut drawn.stops {
            let [c, m, y, k] = inks(&s.color);
            s.color = Color::cmyk(c, m, y, k);
        }
        let mut stops = Vec::with_capacity(drawn.stops.len());
        for (i, a) in drawn.stops.iter().enumerate() {
            stops.push(a.clone());
            if let Some(b) = drawn.stops.get(i + 1).filter(|b| a.offset < b.offset && a.color != b.color) {
                // The curve is steep where a color leaves the range of display RGB.
                stops.extend(mix_stops_within(a, b, MidpointCurve::Straight, PERCEPTUAL_DEPTH, |v| a.color.lerp_keep_model(&b.color, v)));
            }
        }
        Gradient { stops, ..drawn }
    }
}
