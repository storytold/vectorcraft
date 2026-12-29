//! The swatch links of the colors between a gradient's stops.

use super::{Gradient, GradientStop};

impl Gradient {
    /// The gradient at `t` as a stop with a centered midpoint: the color and opacity
    /// [`Self::sample_keep_model`] gives, with the swatch link, tint and process plates there. Between
    /// two stops these are mixed when the stops share an ink ([`GradientStop::shares_ink`]); the stop is
    /// unlinked between others.
    pub fn stop_at(&self, t: f32) -> GradientStop {
        let (color, opacity) = self.sample_keep_model(t);
        let unlinked = GradientStop { opacity, ..GradientStop::new(t, color) };
        let on = |s: &GradientStop| GradientStop { swatch: s.swatch.clone(), tint: s.tint, plates: s.plates, ..unlinked.clone() };
        let (Some(first), Some(last)) = (self.stops.first(), self.stops.last()) else { return unlinked };
        if t <= first.offset {
            return on(first);
        }
        let Some([a, b]) = self.stops.windows(2).find(|w| t <= w[1].offset) else { return on(last) };
        if t == b.offset {
            return on(b);
        }
        let Some(swatch) = a.swatch.as_ref().or(b.swatch.as_ref()).filter(|_| a.shares_ink(b)) else { return unlinked };
        let v = self.painted_midpoints().mix_at(a, b, t);
        let mix = |a: f32, b: f32| a + (b - a) * v;
        let tint = |s: &GradientStop| if s.swatch.is_some() { s.tint } else { 0.0 };
        let plates = (a.plates.is_some() || b.plates.is_some()).then(|| {
            let (from, to) = (a.plates.unwrap_or_default(), b.plates.unwrap_or_default());
            std::array::from_fn(|i| mix(from[i], to[i]))
        });
        GradientStop { swatch: Some(swatch.clone()), tint: mix(tint(a), tint(b)), plates, ..unlinked }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, GradientKind};

    /// The color of a stop links to a swatch between two of its tints and beside paper white, at the
    /// tint the midpoint gives, and not between it and another color.
    #[test]
    fn a_stop_between_tints_of_a_swatch_links_to_it() {
        let ink = Color::rgb(0.8, 0.1, 0.2);
        let tint = |offset, tint| {
            let mut s = GradientStop::new(offset, ink.tinted(tint));
            s.set_color(ink.tinted(tint), Some(("Ink".into(), tint)));
            s
        };
        let white = GradientStop::new(0.5, Color::WHITE);
        let mut g = Gradient::new(GradientKind::Linear, vec![tint(0.0, 1.0), white, tint(0.6, 0.4), GradientStop::new(1.0, Color::BLACK)]);
        g.stops[0].midpoint = 0.25;
        for (t, want) in [(0.0, Some(1.0)), (0.125, Some(0.5)), (0.55, Some(0.2)), (0.8, None), (1.0, None)] {
            let s = g.stop_at(t);
            assert_eq!((s.color, s.opacity), g.sample_keep_model(t), "at {t}");
            match want {
                Some(want) => assert!(s.swatch.as_deref() == Some("Ink") && (s.tint - want).abs() < 1e-4, "at {t}: {s:?}"),
                None => assert_eq!(s.swatch, None, "at {t}"),
            }
        }
    }
}
