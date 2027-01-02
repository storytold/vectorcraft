//! Pieces of a gradient for the slices of a stroke it runs along or across, in the amounts of ink that a
//! writer gives its stops.

use std::ops::RangeInclusive;

use super::{Gradient, GradientKind};

impl Gradient {
    /// Returns a linear gradient with pad spread and the same stops, using the painted midpoint curve
    /// in each part ([`Self::part`]). Returns `None` if any stop offset decreases or is NaN.
    pub fn into_parts(self) -> Option<Gradient> {
        let mut last = f32::NEG_INFINITY;
        for stop in &self.stops {
            if stop.offset.is_nan() || stop.offset < last {
                return None;
            }
            last = stop.offset;
        }
        let (midpoints, method, stops) = (self.painted_midpoints(), self.method, self.stops);
        Some(Gradient { midpoints, method, ..Gradient::new(GradientKind::Linear, stops) })
    }

    /// The indexes of the stops that color a gradient whose offsets do not decrease ([`Self::into_parts`])
    /// from `from` to `to`, either way round: from the last stop at or before that stretch to the first one at
    /// or after it. One place at a sharp step has the first stop there, as in [`cut_stops`]. `None` without
    /// stops.
    pub fn stops_around(&self, from: f32, to: f32) -> Option<RangeInclusive<usize>> {
        let (low, high) = (from.min(to), from.max(to));
        let last = self.stops.len().checked_sub(1)?;
        let end = self.stops.partition_point(|s| s.offset < high).min(last);
        let first = if low < high {
            self.stops.partition_point(|s| s.offset <= low).saturating_sub(1)
        } else if self.stops.get(end)?.offset <= low {
            end
        } else {
            end.saturating_sub(1)
        };
        Some(first..=end.max(first))
    }

    /// The gradient of the stops `range` alone, at their own offsets.
    pub fn part(&self, range: RangeInclusive<usize>) -> Gradient {
        let stops = self.stops.get(range).unwrap_or_default().to_vec();
        Gradient { midpoints: self.midpoints, method: self.method, ..Gradient::new(GradientKind::Linear, stops) }
    }
}

/// The part of `stops`, whose offsets do not decrease, from offset `from` to `to` (either way round), as
/// stops from 0 to 1. `mix` gives the value a fraction of the way from one stop to the next. Of stops at one
/// offset (a sharp step) that is an end of the part, the part has the value on its own side of the step. It
/// has one value throughout when `from == to`, and no stops when `stops` is empty.
pub fn cut_stops<T: Clone>(stops: &[(f32, T)], from: f32, to: f32, mix: impl Fn(&T, &T, f32) -> T) -> Vec<(f32, T)> {
    if to < from {
        let mut cut = cut_stops(stops, to, from, mix);
        cut.reverse();
        for (offset, _) in &mut cut {
            *offset = 1.0 - *offset;
        }
        return cut;
    }
    // The value at `t`, which lies between the stop before `next` and that one.
    let at = |t: f32, next: usize| -> Option<T> {
        let after = stops.get(next);
        let Some(before) = next.checked_sub(1).and_then(|i| stops.get(i)) else { return after.map(|(_, v)| v.clone()) };
        let Some(after) = after else { return Some(before.1.clone()) };
        let part = (t - before.0) / (after.0 - before.0);
        Some(if part >= 1.0 {
            after.1.clone()
        } else if part > 0.0 {
            mix(&before.1, &after.1, part)
        } else {
            before.1.clone()
        })
    };
    let end = stops.partition_point(|(o, _)| *o < to);
    let Some(last) = at(to, end) else { return vec![] };
    let length = to - from;
    if length.is_nan() || length <= 0.0 {
        return vec![(0.0, last.clone()), (1.0, last)];
    }
    let start = stops.partition_point(|(o, _)| *o <= from);
    let first = at(from, start).unwrap_or_else(|| last.clone());
    let mut cut = vec![(0.0, first)];
    cut.extend(stops.get(start..end).unwrap_or_default().iter().map(|(o, v)| ((o - from) / length, v.clone())));
    cut.push((1.0, last));
    cut
}

#[cfg(test)]
mod tests {
    use super::super::{GradientMethod, GradientStop, MidpointCurve};
    use super::*;
    use crate::Color;

    fn cut(stops: &[(f32, f32)], from: f32, to: f32) -> Vec<(f32, f32)> {
        cut_stops(stops, from, to, |a, b, v| a + (b - a) * v)
    }

    #[test]
    fn a_cut_part_mixes_its_ends_and_keeps_the_stops_between_them() {
        let stops = [(0.0, 1.0), (0.5, 0.0), (1.0, 8.0)];
        assert_eq!(cut(&stops, 0.25, 0.75), [(0.0, 0.5), (0.5, 0.0), (1.0, 4.0)]);
        assert_eq!(cut(&stops, 0.75, 0.25), [(0.0, 4.0), (0.5, 0.0), (1.0, 0.5)], "the other way round");
        assert_eq!(cut(&stops, 0.0, 1.0), stops, "all of it");
        assert_eq!(cut(&stops, 0.75, 0.75), [(0.0, 4.0), (1.0, 4.0)], "one place");
        assert_eq!(cut(&[(0.25, 2.0), (0.75, 4.0)], 0.0, 1.0), [(0.0, 2.0), (0.25, 2.0), (0.75, 4.0), (1.0, 4.0)], "padded");
        assert!(cut(&[], 0.0, 1.0).is_empty(), "no stops");
    }

    #[test]
    fn a_part_that_ends_at_a_sharp_step_has_the_value_on_its_side() {
        let stops = [(0.0, 1.0), (0.5, 1.0), (0.5, 3.0), (1.0, 3.0)];
        assert_eq!(cut(&stops, 0.0, 0.5), [(0.0, 1.0), (1.0, 1.0)]);
        assert_eq!(cut(&stops, 0.5, 1.0), [(0.0, 3.0), (1.0, 3.0)]);
        assert_eq!(cut(&stops, 0.25, 0.75), [(0.0, 1.0), (0.5, 1.0), (0.5, 3.0), (1.0, 3.0)]);
    }

    #[test]
    fn into_parts_requires_ordered_offsets_and_keeps_sharp_steps() {
        let stops = [0.0, 0.75, 0.25, 1.0].map(|o| GradientStop::new(o, Color::gray(o))).to_vec();
        assert!(Gradient::new(GradientKind::Linear, stops).into_parts().is_none());

        let stops = vec![GradientStop::new(f32::NAN, Color::gray(0.0))];
        assert!(Gradient::new(GradientKind::Linear, stops).into_parts().is_none());

        let stops = [(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (1.0, 1.0)].map(|(offset, gray)| GradientStop::new(offset, Color::gray(gray))).to_vec();
        let g = Gradient::new(GradientKind::Linear, stops.clone()).into_parts().unwrap();
        assert_eq!(g.stops, stops);
    }

    #[test]
    fn a_part_has_the_stops_around_its_stretch() {
        let stops = [0.0, 0.25, 0.5, 1.0].map(|o| GradientStop::new(o, Color::gray(o))).to_vec();
        let g = Gradient { method: GradientMethod::Perceptual, ..Gradient::new(GradientKind::Radial, stops) }.into_parts().unwrap();
        assert_eq!((g.kind, g.method, g.midpoints), (GradientKind::Linear, GradientMethod::Perceptual, MidpointCurve::Straight));
        assert_eq!(g.stops_around(0.3, 0.4), Some(1..=2));
        assert_eq!(g.stops_around(0.4, 0.3), Some(1..=2));
        assert_eq!(g.stops_around(0.25, 0.5), Some(1..=2));
        assert_eq!(g.stops_around(0.1, 0.9), Some(0..=3));
        assert_eq!(g.stops_around(1.0, 1.0), Some(3..=3));
        assert_eq!(g.stops_around(0.3, 0.3), Some(1..=2));
        let step = Gradient::new(GradientKind::Linear, [0.0, 0.5, 0.5, 1.0].map(|o| GradientStop::new(o, Color::gray(o))).to_vec());
        assert_eq!([(0.0, 0.5), (0.5, 0.5), (0.5, 1.0)].map(|(from, to)| step.stops_around(from, to)), [Some(0..=1), Some(1..=1), Some(2..=3)]);
        let part = g.part(1..=2);
        assert_eq!(part.stops.iter().map(|s| s.offset).collect::<Vec<_>>(), [0.25, 0.5]);
        assert_eq!(Gradient::new(GradientKind::Linear, vec![]).stops_around(0.0, 1.0), None);
    }
}
