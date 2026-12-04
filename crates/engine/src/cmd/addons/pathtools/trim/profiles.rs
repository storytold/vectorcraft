//! Width profiles through a trim: a piece takes the part of its path's profile it was, and two
//! paths joined end to end take their two profiles one after the other.

use vectorcraft_doc::{AppearanceItem, Document, NodeId, WidthProfile};
use vectorcraft_geom::SubPath;
use vectorcraft_geom::kurbo::{ParamCurve, ParamCurveArclen};

/// How exactly lengths are measured (pt).
const ACCURACY: f64 = 1e-3;
/// How near two positions along a path (0..1) count as one.
const NEAR: f64 = 1e-9;
/// How many widths a part takes along it besides its profile's own points, so that it keeps the
/// curve the profile draws between them.
const SAMPLES: usize = 16;

/// The distance along `sp` to position `u`: a segment's index plus the parameter on it, past the
/// segment count on a closed subpath where it runs round again.
pub(super) fn length_at(sp: &SubPath, u: f64) -> f64 {
    let n = sp.segment_count();
    if n == 0 || !u.is_finite() || u <= 0.0 {
        return 0.0;
    }
    let lengths: Vec<f64> = (0..n).map(|i| sp.segment(i).arclen(ACCURACY)).collect();
    let total: f64 = lengths.iter().sum();
    let laps = (u / n as f64).floor();
    let rest = u - laps * n as f64;
    let i = (rest.floor() as usize).min(n - 1);
    let t = (rest - i as f64).clamp(0.0, 1.0);
    laps * total + lengths[..i].iter().sum::<f64>() + sp.segment(i).subsegment(0.0..t).arclen(ACCURACY)
}

/// The profile's widths at `u`, which may run past 1 round a closed path.
fn at(p: &WidthProfile, u: f64) -> (f64, f64) {
    p.at(if u > 1.0 { u - 1.0 } else { u })
}

/// The part of `p` from `a` to `b` (fractions of its path's length; `b` past 1 runs on round a
/// closed path), as the profile of a path that is just that part.
pub(super) fn part(p: &WidthProfile, a: f64, b: f64) -> WidthProfile {
    let span = b - a;
    if !span.is_finite() || span <= NEAR || p.points.is_empty() {
        return p.clone();
    }
    // The profile's own points inside the part, steps included.
    let own: Vec<f64> =
        [0.0, 1.0].iter().flat_map(|lap| p.points.iter().map(move |q| q.0 + lap)).filter(|u| *u > a + NEAR && *u < b - NEAR).collect();
    let mut points: Vec<(f64, f64, f64)> = vec![];
    for lap in [0.0, 1.0] {
        for &(t, l, r) in &p.points {
            let u = t + lap;
            if u > a + NEAR && u < b - NEAR {
                points.push(((u - a) / span, l, r));
            }
        }
    }
    for i in 0..=SAMPLES {
        let u = a + span * i as f64 / SAMPLES as f64;
        if own.iter().any(|o| (o - u).abs() <= NEAR) {
            continue;
        }
        let (l, r) = at(p, u);
        points.push(((u - a) / span, l, r));
    }
    // Stable: a step's two points keep their order.
    points.sort_by(|x, y| x.0.total_cmp(&y.0));
    WidthProfile { points }
}

/// `p` for the path run the other way: positions from the other end, sides swapped.
pub(super) fn reversed(p: &WidthProfile) -> WidthProfile {
    WidthProfile { points: p.points.iter().rev().map(|&(t, l, r)| (1.0 - t, r, l)).collect() }
}

/// A plain width all along, for a path without a profile joined to one with.
fn plain() -> WidthProfile {
    WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }
}

/// The profile of a path `x` (`lx` long) followed by `y` (`ly` long).
pub(super) fn welded(x: &WidthProfile, lx: f64, y: &WidthProfile, ly: f64) -> WidthProfile {
    let total = lx + ly;
    if !total.is_finite() || total <= 0.0 {
        return x.clone();
    }
    let (x, y) = (if x.points.is_empty() { plain() } else { x.clone() }, if y.points.is_empty() { plain() } else { y.clone() });
    let first = x.points.iter().map(|&(t, l, r)| (t * lx / total, l, r));
    let second = y.points.iter().map(|&(t, l, r)| ((lx + t * ly) / total, l, r));
    WidthProfile { points: first.chain(second).collect() }
}

/// The width profiles of `id`'s strokes, in their order (None: a stroke without one).
pub(super) fn of(d: &Document, id: NodeId) -> Vec<Option<WidthProfile>> {
    d.node(id).map_or_else(Vec::new, |n| {
        n.appearance
            .items
            .iter()
            .filter_map(|i| match i {
                AppearanceItem::Stroke(s) => Some(s.profile.clone()),
                AppearanceItem::Fill(_) => None,
            })
            .collect()
    })
}

/// Give `id`'s strokes the profiles `f` makes from each stroke's index and profile; strokes
/// without one stay so.
pub(super) fn set(d: &mut Document, id: NodeId, f: impl Fn(usize, &WidthProfile) -> Option<WidthProfile>) {
    let Some(n) = d.node_mut(id) else { return };
    if !n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.profile.is_some())) {
        return;
    }
    let mut k = 0;
    for item in n.appearance.items.iter_mut() {
        if let AppearanceItem::Stroke(s) = item {
            if let Some(p) = &s.profile
                && let Some(new) = f(k, p)
            {
                s.profile = Some(new);
            }
            k += 1;
        }
    }
}

/// Give each of `id`'s strokes the profile `f` makes from its index and profile (`None`: it has
/// none); `f` returning `None` leaves the stroke as it is.
pub(super) fn set_each(d: &mut Document, id: NodeId, f: impl Fn(usize, Option<&WidthProfile>) -> Option<WidthProfile>) {
    let Some(n) = d.node_mut(id) else { return };
    let mut k = 0;
    for item in n.appearance.items.iter_mut() {
        if let AppearanceItem::Stroke(s) = item {
            if let Some(new) = f(k, s.profile.as_ref()) {
                s.profile = Some(new);
            }
            k += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens() -> WidthProfile {
        WidthProfile::lens()
    }

    #[test]
    fn a_part_keeps_the_widths_it_had() {
        let p = lens();
        let half = part(&p, 0.0, 0.5);
        for u in [0.0, 0.3, 0.7, 1.0] {
            let (want, got) = (p.at(u * 0.5), half.at(u));
            assert!((want.0 - got.0).abs() < 0.02 && (want.1 - got.1).abs() < 0.02, "{u}: {want:?} {got:?}");
        }
        // Round the start of a closed path: from three quarters to a quarter of the next lap.
        let round = part(&p, 0.75, 1.25);
        assert!(round.at(0.5).0 < round.at(0.0).0, "narrow where the lens is narrow");
    }

    #[test]
    fn welded_profiles_run_one_after_the_other_and_reversing_swaps_the_sides() {
        let x = WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let y = WidthProfile { points: vec![(0.0, 0.2, 0.2), (1.0, 0.2, 0.2)] };
        let w = welded(&x, 100.0, &y, 300.0);
        assert!(w.at(0.2).0 > w.at(0.8).0, "the first quarter is x's width, the rest y's");
        let side = WidthProfile { points: vec![(0.0, 1.0, 0.5), (1.0, 1.0, 0.5)] };
        assert_eq!(reversed(&side).at(0.3), (0.5, 1.0));
    }
}
