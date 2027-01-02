//! Stops for renderers that mix colors premultiplied by their opacity, as CSS gradients do.

use std::borrow::Cow;

use super::PERCEPTUAL_TOLERANCE;
use crate::Color;
use crate::cms;

/// A gradient stop as [`super::Gradient::expanded_stops`] gives it: offset, color and opacity.
pub type ExpandedStop = (f32, Color, f32);

/// The stops [`premultiplied_stops`] gives.
#[derive(Clone, Debug, PartialEq)]
pub struct PremultipliedStops<'a> {
    /// The stops, borrowed when none were added.
    pub stops: Cow<'a, [ExpandedStop]>,
    /// Whether the stop limit left out stops that the mix needs.
    pub limited: bool,
}

/// `stops` for a renderer that mixes premultiplied colors between two stops
/// (<https://www.w3.org/TR/css-images-3/#coloring-gradient-line>), so that it shows the colors and
/// opacities mixed each on its own, as the canvas does. Between two stops that differ in both color
/// and opacity it gets more stops, evenly spaced: as many as keep what shows on any backdrop within
/// half a color level. When that makes more than `most` stops, the added ones are spaced wider
/// until they fit. `stops` come back as they are when there is nothing to add or no room for it.
pub fn premultiplied_stops(stops: &[ExpandedStop], most: usize) -> PremultipliedStops<'_> {
    // CSS moves each offset up to the largest offset before it.
    let spans: Vec<_> = stops
        .windows(2)
        .scan(f32::NEG_INFINITY, |left, w| {
            *left = (*left).max(w[0].0);
            Some((*left, stray(*left, &w[0], &w[1])))
        })
        .collect();
    let mut tolerance = PERCEPTUAL_TOLERANCE;
    let mut limited = false;
    let added = loop {
        let mut added = 0;
        for (&(left, stray), next) in spans.iter().zip(stops.iter().skip(1)) {
            between((left, next.0), stray, tolerance, |_| added += 1);
        }
        if added == 0 || stops.len().saturating_add(added) <= most {
            break added;
        }
        limited = true;
        tolerance *= 1.25;
    };
    if added == 0 {
        return PremultipliedStops { stops: Cow::Borrowed(stops), limited };
    }
    let mut out = Vec::with_capacity(stops.len() + added);
    for (i, &stop) in stops.iter().enumerate() {
        out.push(stop);
        let (Some(&next), Some(&(t0, stray))) = (stops.get(i + 1), spans.get(i)) else { continue };
        let ((_, c0, o0), (t1, c1, o1)) = (stop, next);
        let (o0, o1) = (o0.clamp(0.0, 1.0), o1.clamp(0.0, 1.0));
        between((t0, t1), stray, tolerance, |t| {
            // The mix at the offset as it was rounded.
            let v = (t - t0) / (t1 - t0);
            // Lab keeps the display mix outside the working RGB gamut.
            let color = Color::from_display_rgb_in(c0.lerp_display(&c1, v), cms::Model::Lab);
            out.push((t, color, o0 + (o1 - o0) * v));
        });
    }
    PremultipliedStops { stops: Cow::Owned(out), limited }
}

/// Give `add` the offsets between `t0` and `t1`, in ascending order, that cut a mix that strays by `stray`
/// into parts that stray by at most `tolerance`: even ones, each rounded to an `f32`, and the middle of a
/// part that the rounding leaves too wide. Two neighboring `f32` have no offset between them, so a span of
/// fewer steps than parts gets each of its steps once.
fn between((t0, t1): (f32, f32), stray: f32, tolerance: f32, mut add: impl FnMut(f32)) {
    /// How much (as a share) a part may pass the tolerance, for the rounding of its own ends.
    const ROUNDING: f64 = 1e-3;
    let n = pieces(stray, tolerance);
    let (from, span) = (f64::from(t0), f64::from(t1) - f64::from(t0));
    let strays = |a: f32, b: f32| {
        let share = (f64::from(b) - f64::from(a)) / span;
        f64::from(stray) * share * share > f64::from(tolerance) * (1.0 + ROUNDING)
    };
    let mut last = t0;
    for k in 1..=n {
        let end = k == n;
        let t = if end { t1 } else { (from + span * k as f64 / n as f64) as f32 };
        if t <= last || (!end && t >= t1) {
            continue;
        }
        let middle = ((f64::from(last) + f64::from(t)) / 2.0) as f32;
        if last < middle && middle < t && strays(last, t) {
            add(middle);
        }
        if !end {
            add(t);
        }
        last = t;
    }
}

/// How far (display RGB, 0..1) the premultiplied mix between two stops strays from the separate one
/// where it strays most, halfway between them, as shown on a backdrop: a quarter of the difference in
/// color times the difference in opacity. 0 when `b` is no farther than `left`, the largest offset up
/// to `a`: the two have no mix then.
fn stray(left: f32, a: &ExpandedStop, b: &ExpandedStop) -> f32 {
    let opacity = (b.2.clamp(0.0, 1.0) - a.2.clamp(0.0, 1.0)).abs();
    if b.0 <= left || opacity == 0.0 || a.1 == b.1 {
        return 0.0;
    }
    let level = |v: f32| v.clamp(0.0, 1.0);
    let color = a.1.to_rgb().into_iter().zip(b.1.to_rgb()).map(|(x, y)| (level(y) - level(x)).abs()).fold(0.0, f32::max);
    color * opacity / 4.0
}

/// How many even pieces keep a mix that strays by `stray` within `tolerance` in each of them: the
/// stray falls with the square of their number.
fn pieces(stray: f32, tolerance: f32) -> usize {
    ((stray / tolerance).sqrt().ceil() as usize).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The premultiplied color and the opacity halfway between two stops, as CSS mixes them.
    fn css_half(a: &ExpandedStop, b: &ExpandedStop) -> ([f32; 3], f32) {
        let (from, to) = (a.1.to_rgb(), b.1.to_rgb());
        (std::array::from_fn(|k| (from[k] * a.2 + to[k] * b.2) / 2.0), (a.2 + b.2) / 2.0)
    }

    /// Red to clear blue: halfway between any two of the stops the premultiplied mix is the separate
    /// one within half a color level, and the first and last stops stay.
    #[test]
    fn added_stops_keep_the_premultiplied_mix_near_the_separate_one() {
        let ends = [(0.25, Color::rgb8(255, 0, 0), 1.0), (0.75, Color::rgb8(0, 0, 255), 0.0)];
        let PremultipliedStops { stops, limited } = premultiplied_stops(&ends, 1000);
        assert_eq!((stops[0], stops[stops.len() - 1], limited), (ends[0], ends[1], false));
        assert!(stops.len() > 3 && stops.windows(2).all(|w| w[0].0 < w[1].0), "{stops:?}");
        for w in stops.windows(2) {
            let v = ((w[0].0 + w[1].0) / 2.0 - 0.25) / 0.5;
            let (css, opacity) = css_half(&w[0], &w[1]);
            assert!((opacity - (1.0 - v)).abs() < 1e-5, "{opacity} at {v}");
            for (shown, want) in css.iter().zip([1.0 - v, 0.0, v]) {
                assert!((shown - want * opacity).abs() < 0.5 / 255.0, "{css:?} at {v}");
            }
        }
    }

    /// An added stop shows the mix of its neighbors' display colors, also one the working RGB space
    /// can't hold.
    #[test]
    fn added_stops_keep_the_display_mix_in_a_narrow_working_space() {
        let narrow = cms::register_icc(&crate::tests::narrow_rgb_icc(), Some("Premultiplied Stops Narrow RGB".into())).unwrap().name;
        let settings = cms::ColorSettings { rgb: narrow.clone(), ..Default::default() };
        let red = |r| Color::from_display_rgb_in([r, 0.0, 0.0], cms::Model::Lab);
        let ends = [(0.0, red(1.0), 1.0), (1.0, red(0.5), 0.0)];
        let (t, got, want) = cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let (t, color, _) = premultiplied_stops(&ends, 1000).stops[1];
            (t, color.to_rgb(), ends[0].1.lerp_display(&ends[1].1, t))
        });
        assert!(cms::unregister_icc(&narrow));
        assert!(0.0 < t && t < 1.0);
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.5 / 255.0), "{got:?} at {t}, expected {want:?}");
    }

    /// Stops that differ in color or in opacity alone mix the same way either way, and two at one
    /// offset have no mix between them.
    #[test]
    fn stops_without_a_difference_in_both_stay_as_they_are() {
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        let stops = [(0.0, red, 1.0), (0.4, red, 0.2), (0.6, blue, 0.2), (0.6, red, 1.0), (1.0, blue, 1.0)];
        for list in [&stops[..], &[]] {
            assert_eq!(premultiplied_stops(list, 1000), PremultipliedStops { stops: Cow::Borrowed(list), limited: false });
        }
    }

    /// Between stops a few `f32` steps apart, the parts that rounding leaves too wide are cut once more, so no
    /// two neighbors with a step between them stray farther than the others.
    #[test]
    fn added_stops_hold_the_tolerance_at_their_rounded_offsets() {
        let step = f32::EPSILON / 2.0;
        // The offsets from 0.5 in steps, and the stops a span of that many steps gets: at most a 13th apart.
        for (steps, want) in [(1u16, 0), (2, 1), (5, 4), (20, 19), (26, 12)] {
            let ends = [(0.5, Color::BLACK, 1.0), (0.5 + f32::from(steps) * step, Color::WHITE, 0.0)];
            let PremultipliedStops { stops, limited } = premultiplied_stops(&ends, 1000);
            assert_eq!((stops.len() - 2, limited), (want, false), "{steps} steps");
            for w in stops.windows(2) {
                let apart = (w[1].0 - w[0].0) / step;
                let stray = 0.25 * (apart / f32::from(steps)).powi(2);
                assert!(apart > 0.5, "{steps} steps: {stops:?}");
                assert!(apart < 1.5 || stray <= PERCEPTUAL_TOLERANCE * 1.01, "{steps} steps: {apart} apart");
            }
        }
    }

    /// Stops with no `f32` between them take nothing from the limit, so the span that has room for stops gets
    /// all it needs.
    #[test]
    fn neighboring_offsets_do_not_count_toward_the_limit() {
        let step = f32::EPSILON / 2.0;
        let mut stops: Vec<ExpandedStop> = (0..2000u16)
            .map(|i| {
                let (color, opacity) = if i.is_multiple_of(2) { (Color::BLACK, 1.0) } else { (Color::WHITE, 0.0) };
                (0.5 + f32::from(i) * step, color, opacity)
            })
            .collect();
        stops.push((1.0, Color::BLACK, 1.0));
        let got = premultiplied_stops(&stops, 16_384);
        assert_eq!((got.stops.len(), got.limited), (2013, false));
        assert_eq!(got.stops[..2000], stops[..2000]);
    }

    /// Added stops follow CSS's adjusted offsets and keep the original stops intact.
    #[test]
    fn added_stops_follow_the_largest_earlier_offset() {
        let (black, white) = (Color::BLACK, Color::WHITE);
        let ends = [(0.0, black, 1.0), (0.6, white, 0.0), (0.2, black, 1.0), (1.0, white, 0.0)];
        let got = premultiplied_stops(&ends, 1000).stops;
        let second = got.iter().position(|s| *s == ends[1]).unwrap();
        assert_eq!(got[second + 1], ends[2]);
        let added = &got[second + 2..got.len() - 1];
        assert!(!added.is_empty() && added.iter().all(|s| s.0 > 0.6), "{added:?}");
        assert_eq!((got[0], got[got.len() - 1]), (ends[0], ends[3]));
    }

    /// The stops added are fewer where all of them would pass the limit, and none where the stops
    /// alone reach it.
    #[test]
    fn added_stops_fit_the_limit() {
        let stops = [(0.0, Color::BLACK, 1.0), (0.5, Color::WHITE, 0.0), (1.0, Color::BLACK, 1.0)];
        let all = premultiplied_stops(&stops, 1000).stops.len();
        assert!(!premultiplied_stops(&stops, all).limited);
        let fewer = premultiplied_stops(&stops, all - 1);
        assert!(3 < fewer.stops.len() && fewer.stops.len() < all && fewer.limited, "{fewer:?} of {all}");
        assert!(fewer.stops.len() * 3 >= all * 2, "{fewer:?} of {all}");
        let none = premultiplied_stops(&stops, 3);
        assert_eq!((none.stops.as_ref(), none.limited), (&stops[..], true));
    }

    /// Offsets with no number between them get no stop, and one between two that are two numbers
    /// apart has the opacity halfway between the clamped opacities.
    #[test]
    fn neighboring_offsets_get_the_mix_at_the_offsets_between_them() {
        let (a, middle) = (0.5f32, 0.5f32.next_up());
        let to = |t| [(a, Color::BLACK, 2.0), (t, Color::WHITE, 0.0)];
        let adjacent = to(middle);
        let got = premultiplied_stops(&adjacent, 1000).stops;
        assert!(matches!(got, Cow::Borrowed(_)));
        assert_eq!(got.as_ref(), adjacent);
        let wider = to(middle.next_up());
        let got = premultiplied_stops(&wider, 1000).stops.into_owned();
        assert_eq!(got.iter().map(|s| (s.0, s.2)).collect::<Vec<_>>(), [(a, 2.0), (middle, 0.5), (middle.next_up(), 0.0)]);
    }
}
