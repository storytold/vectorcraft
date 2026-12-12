//! The ends of a Pencil or Paintbrush stroke. A hand that slows down, stops or has just pressed
//! wobbles by a few pixels, and each wobble would give the stroke a tiny segment at its end that
//! points somewhere else. [`settle_ends`] draws an end that wobbles as one straight stretch instead,
//! so it points where the stroke is heading.

use craft_geom::Point;

/// The shortest stretch each end is drawn straight over, in screen pixels, and the longest it
/// grows to with the Fidelity ([`END_PER_FIDELITY`]). VectorCraft's own values, as are the others
/// here.
const END_PX: (f64, f64) = (8.0, 16.0);
/// How many Fidelities long that stretch is.
const END_PER_FIDELITY: f64 = 5.0;
/// The shortest step between two points moved onto the stretch, as a share of it.
const MIN_STEP: f64 = 0.125;
/// The cosine of how far a step in that stretch turns from the way the stretch goes before the end
/// counts as wobbling (60°).
const WOBBLE_COS: f64 = 0.5;
/// How many of those stretches a nearly straight end may be drawn straight over.
const STRAIGHT_STRETCHES: f64 = 3.0;
/// How far from a straight line the points of a nearly straight end may lie, in screen pixels: the
/// Fidelity, within this range.
const STRAIGHT_PX: (f64, f64) = (1.0, 3.0);
/// The largest share of a short stroke's size (the diagonal of its bounds) the stretch takes, so a
/// dot, a tick or a small loop keeps its shape.
const SHARE_OF_STROKE: f64 = 0.25;
/// The most points past the stretch looked at for a nearly straight end.
const MAX_LOOK_BACK: usize = 128;

/// How far the ends of a stroke are settled, in the units of its points.
#[derive(Clone, Copy)]
pub(super) struct Settle {
    /// Every point this near an end lies on the straight stretch to it.
    stretch: f64,
    /// How far from that stretch the points past it may lie for it to run on past them.
    off: f64,
}

impl Settle {
    /// The stretch for a Fidelity of `fidelity` screen pixels where a screen pixel is `pixel` long.
    pub(super) fn new(fidelity: f64, pixel: f64) -> Self {
        Self { stretch: (fidelity * END_PER_FIDELITY).clamp(END_PX.0, END_PX.1) * pixel, off: fidelity.clamp(STRAIGHT_PX.0, STRAIGHT_PX.1) * pixel }
    }
}

/// Stroke `pts` with both ends settled: which of `pts` each point left is, and where it lies. The
/// first and the last point stay where they are. Where an end wobbles ([`wobbles`]), the points near
/// it move onto the straight stretch to it, so each keeps what the pen read there, and those that
/// would turn back along it go. Every other point stays as it is.
pub(super) fn settle_ends(pts: &[Point], by: Settle) -> Vec<(usize, Point)> {
    let mut out: Vec<(usize, Point)> = pts.iter().copied().enumerate().collect();
    let stretch = by.stretch.min(size_up_to(pts, by.stretch / SHARE_OF_STROKE) * SHARE_OF_STROKE);
    if out.len() < 3 || !(stretch.is_finite() && stretch > 0.0) {
        return out;
    }
    let by = Settle { stretch, ..by };
    settle_last(&mut out, by);
    out.reverse();
    settle_last(&mut out, by);
    out.reverse();
    out
}

/// The diagonal of the bounds of `pts`, or the first diagonal past `enough` on the way there.
fn size_up_to(pts: &[Point], enough: f64) -> f64 {
    let Some((&first, rest)) = pts.split_first() else { return 0.0 };
    let (mut lo, mut hi, mut size) = (first, first, 0.0);
    for p in rest {
        lo = Point::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Point::new(hi.x.max(p.x), hi.y.max(p.y));
        size = lo.distance(hi);
        if size >= enough {
            break;
        }
    }
    size
}

/// Whether `pts` turns away from the way it goes from its first point to its last: a step of it
/// more than 60° ([`WOBBLE_COS`]) off that direction.
fn wobbles(pts: &[(usize, Point)]) -> bool {
    let (Some((_, a)), Some((_, b))) = (pts.first(), pts.last()) else { return false };
    let line = *b - *a;
    pts.windows(2).any(|w| {
        let step = w[1].1 - w[0].1;
        step.dot(line) < WOBBLE_COS * step.hypot() * line.hypot()
    })
}

/// Draw the end of `pts` as one straight stretch when it wobbles there: from the last point farther
/// than the stretch from the end, or from a point before it while everything between lies nearly on
/// the line.
fn settle_last(pts: &mut Vec<(usize, Point)>, by: Settle) {
    let Some(&(last, end)) = pts.last() else { return };
    let Some(near) = pts.iter().rposition(|(_, p)| p.distance(end) > by.stretch) else { return };
    if !pts.get(near..).is_some_and(wobbles) {
        return;
    }
    let mut from = near;
    for i in (near.saturating_sub(MAX_LOOK_BACK)..near).rev() {
        let Some(&(_, p)) = pts.get(i) else { break };
        // A point no farther from the end than the one after it turns back: the stretch stops there.
        let farther = pts.get(from).is_some_and(|(_, q)| p.distance(end) > q.distance(end));
        let straight = farther && p.distance(end) <= by.stretch * STRAIGHT_STRETCHES;
        if !(straight && pts.get(from..=near).is_some_and(|between| between.iter().all(|(_, q)| off_line(*q, p, end) <= by.off))) {
            break;
        }
        from = i;
    }
    let Some(&(_, start)) = pts.get(from) else { return };
    let line = end - start;
    let len = line.hypot();
    let moved = pts.split_off(from + 1);
    // The steps along the line, none so short beside its neighbors that the curve fitted through
    // the points would run past one of them and back.
    let gap = by.stretch * MIN_STEP;
    let mut along = 0.0;
    for (i, p) in moved {
        let d = (p - start).dot(line) / len;
        if i != last && d >= along + gap && d <= len - gap {
            // The step to the end is at least a quarter of the one before it.
            if (len - d) * 4.0 < d - along {
                break;
            }
            along = d;
            pts.push((i, start + line * (d / len)));
        }
    }
    pts.push((last, end));
}

/// How far `q` lies from the line through `a` and `b`, two different points.
fn off_line(q: Point, a: Point, b: Point) -> f64 {
    let line = b - a;
    line.cross(q - a).abs() / line.hypot()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_FIDELITY: f64 = 1.5;

    fn settled(pts: &[(f64, f64)]) -> Vec<(usize, Point)> {
        let pts: Vec<Point> = pts.iter().map(|&(x, y)| Point::new(x, y)).collect();
        settle_ends(&pts, Settle::new(DEFAULT_FIDELITY, 1.0))
    }

    /// A level line of one point every 3 px.
    fn level() -> Vec<(f64, f64)> {
        (0..=30).map(|i| (f64::from(i) * 3.0, 0.0)).collect()
    }

    /// A pointer that goes past and comes back leaves no point that turns back, and the stroke
    /// still ends where the pointer is. The same holds for one that wobbles after the press.
    #[test]
    fn a_wobble_at_either_end_never_turns_back() {
        let mut end = level();
        end.extend([(92.0, 1.0), (89.0, -1.0), (91.0, 1.5), (87.5, -1.0), (88.0, 0.5)]);
        let start: Vec<(f64, f64)> = end.iter().rev().copied().collect();
        for (pts, step) in [(end, 1.0), (start, -1.0)] {
            let out = settled(&pts);
            let (first, last) = (out[0].1, out[out.len() - 1].1);
            assert_eq!([(first.x, first.y), (last.x, last.y)], [pts[0], pts[pts.len() - 1]]);
            assert!(out.len() > 20, "the line before the wobble stays: {out:?}");
            assert!(out.windows(2).all(|w| (w[1].1.x - w[0].1.x) * step > 0.0 && w[1].0 > w[0].0), "{out:?}");
            assert!(out.iter().all(|o| pts[o.0].0 != 87.5), "a step of half a pixel is left out: {out:?}");
        }
    }

    /// The last step of a settled end is not much shorter than the one before it, here 7 px: the
    /// curve fitted through them would run past the end and back.
    #[test]
    fn the_last_step_is_not_much_shorter_than_the_one_before() {
        let mut pts: Vec<(f64, f64)> = (0..=12).map(|i| (f64::from(i) * 7.0, 0.0)).collect();
        pts.extend([(87.0, 0.5), (85.2, 0.0)]);
        let out = settled(&pts);
        let steps: Vec<f64> = out.windows(2).map(|w| w[0].1.distance(w[1].1)).collect();
        let n = steps.len();
        assert!(n > 1 && steps[n - 1] * 4.0 >= steps[n - 2], "{out:?}");
    }

    /// A corner farther from the end than the stretch stays where it is while the end past it
    /// wobbles, and so does everything before it.
    #[test]
    fn a_corner_past_the_stretch_stays() {
        let mut pts = level();
        pts.extend([(87.0, 5.0), (84.0, 10.0), (81.0, 15.0), (78.0, 20.0), (81.0, 19.0), (77.0, 21.0)]);
        let out = settled(&pts);
        assert!(out.len() < pts.len(), "the wobble goes: {out:?}");
        for (i, &(x, y)) in pts.iter().enumerate().take(level().len()) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A stroke that curves up to its end without a wobble keeps every point where it was drawn.
    #[test]
    fn a_curve_without_a_wobble_is_unchanged() {
        let arc = |i: i32| (f64::from(i) * 2.0 / 15.0).sin_cos();
        let pts: Vec<(f64, f64)> = (0..=20).map(arc).map(|(s, c)| (15.0 * c, 15.0 * s)).collect();
        let want: Vec<(usize, Point)> = pts.iter().map(|&(x, y)| Point::new(x, y)).enumerate().collect();
        assert_eq!(settled(&pts), want);
    }

    /// A loop not much wider than the stretch, back at its start, keeps its shape.
    #[test]
    fn a_small_loop_keeps_its_shape() {
        let pts: Vec<(f64, f64)> = (0..=16).map(|i| (f64::from(i) * 22.5).to_radians().sin_cos()).map(|(sin, cos)| (4.1 * cos, 4.1 * sin)).collect();
        let want: Vec<(usize, Point)> = pts.iter().map(|&(x, y)| Point::new(x, y)).enumerate().collect();
        assert_eq!(settled(&pts), want);
    }

    /// Strokes with no stretch to settle come back as they are: one point, two, and points all in
    /// one place.
    #[test]
    fn a_stroke_without_length_is_unchanged() {
        for pts in [vec![], vec![(1.0, 2.0)], vec![(0.0, 0.0), (1.0, 0.0)], vec![(3.0, 3.0); 4]] {
            let want: Vec<(usize, Point)> = pts.iter().map(|&(x, y)| Point::new(x, y)).enumerate().collect();
            assert_eq!(settled(&pts), want);
        }
    }

    /// A higher Fidelity settles a longer stretch, and the stretch follows the zoom.
    #[test]
    fn the_stretch_follows_the_fidelity_and_the_zoom() {
        let (fine, coarse) = (Settle::new(0.5, 1.0), Settle::new(2.5, 1.0));
        assert!(coarse.stretch > fine.stretch && coarse.off > fine.off);
        let zoomed = Settle::new(2.5, 0.25);
        assert_eq!((zoomed.stretch, zoomed.off), (coarse.stretch / 4.0, coarse.off / 4.0));
    }
}
