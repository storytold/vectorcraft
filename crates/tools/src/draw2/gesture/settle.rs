//! The ends of a Pencil or Paintbrush stroke. A hand that slows down, stops or has just pressed
//! wobbles by a few pixels, and each wobble would give the stroke a tiny segment at its end that
//! points somewhere else. [`settle_ends`] draws an end that wobbles as one straight stretch instead,
//! so it points where the stroke is heading. A wobble the hand made at a pause, which the pointer
//! has since moved on from, is taken out of the middle of the stroke the same way
//! ([`pause_wobbles`]).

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
/// The cosine of the turn past which the stroke turns back on itself (135°).
const TURN_BACK_COS: f64 = -std::f64::consts::FRAC_1_SQRT_2;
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
/// would turn back along it go. A wobble at a pause past the ends ([`pause_wobbles`]) splits the
/// stroke at the first ordinary sharp turn after the run's last turn back, or at the last turn
/// back itself if no ordinary sharp turn follows and the run has at least two sharp turns. The
/// part before the split is settled towards it the same way, but its straight stretch starts no
/// earlier than the last ordinary sharp corner in the run before its first turn back, or the sharp
/// turn preceding the run if there is no such ordinary corner. That corner and the points before
/// it are unchanged by that cleanup. In a split stroke, a part whose points all lie within the
/// stretch of its end is settled from its first point, or from that bound when it is later,
/// provided the part wobbles; this covers the stroke's end while the pointer still wobbles there.
/// The stroke's start is settled without this bound, and only if some point is farther than the
/// stretch from it, as is its end when the stroke is not split. Points outside the settled
/// stretches stay as drawn.
pub(super) fn settle_ends(pts: &[Point], by: Settle) -> Vec<(usize, Point)> {
    let mut rest: Vec<(usize, Point)> = pts.iter().copied().enumerate().collect();
    let stretch = by.stretch.min(size_up_to(pts, by.stretch / SHARE_OF_STROKE) * SHARE_OF_STROKE);
    if rest.len() < 3 || !(stretch.is_finite() && stretch > 0.0) {
        return rest;
    }
    let by = Settle { stretch, ..by };
    // The parts from the last to the first; each but the first starts where the one before ends.
    let mut parts = vec![];
    let mut lower_bound: Option<usize> = None;
    for (at, corner) in pause_wobbles(&rest, stretch).into_iter().rev() {
        let part = rest.split_off(at);
        rest.extend(part.first().copied());
        parts.push((part, lower_bound.map(|from| from.saturating_sub(at))));
        lower_bound = corner;
    }
    parts.push((rest, lower_bound));
    let mut out: Vec<(usize, Point)> = Vec::with_capacity(pts.len());
    let split = parts.len() > 1;
    for (mut part, lower_bound) in parts.into_iter().rev() {
        settle_last(&mut part, by, lower_bound, split);
        // A part after a split starts at the turn the pointer went on from, which stays.
        if out.is_empty() {
            part.reverse();
            settle_last(&mut part, by, None, false);
            part.reverse();
        }
        let joined = out.last().zip(part.first()).is_some_and(|(a, b)| a.0 == b.0);
        out.extend(part.into_iter().skip(usize::from(joined)));
    }
    out
}

/// Where `pts` wobbles at a pause that the stroke has moved on from: pairs of positions in `pts`,
/// each giving the first ordinary sharp turn (over 60°, [`WOBBLE_COS`], but not a turn back) after
/// the last turn back (over 135°, [`TURN_BACK_COS`]), or the last turn back itself if no ordinary
/// sharp turn follows and the run has at least two sharp turns. Each pair also gives an optional
/// cleanup bound: the last ordinary sharp corner before the first turn back in the run, or the
/// sharp turn preceding the run if there is no such corner.
/// A candidate needs at least two sharp turns and a turn back. Its bounds from the first turn back
/// onward must have a diagonal at most `stretch`; those turns must be at or after the first point
/// farther than `stretch` from the start, and its turns back at or before the last point farther
/// than `stretch` from the end. [`Run`] describes how candidates join and restart. Turns are measured
/// between points at least [`MIN_STEP`] of the stretch apart. Turns after the split stay as drawn.
fn pause_wobbles(pts: &[(usize, Point)], stretch: f64) -> Vec<(usize, Option<usize>)> {
    let (Some(&(_, first)), Some(&(_, last))) = (pts.first(), pts.last()) else { return vec![] };
    let gap = stretch * MIN_STEP;
    // Each sharp turn: where in `pts` it is, where it lies and whether it turns back. Only the last
    // two points at least `gap` apart need to be retained between accepted samples.
    let mut previous = None;
    let mut latest: Option<(usize, Point)> = None;
    let sharp = pts.iter().enumerate().filter_map(|(index, &(_, c))| {
        if !latest.is_none_or(|(_, q)| q.distance(c) >= gap) {
            return None;
        }
        let before = previous;
        previous = latest.replace((index, c));
        let (_, a) = before?;
        let (at, b) = previous?;
        let (into, out) = (b - a, c - b);
        let cos = into.dot(out) / (into.hypot() * out.hypot());
        (cos < WOBBLE_COS).then_some((at, b, cos < TURN_BACK_COS))
    });
    // [`settle_last`] settles the points after the last one farther than the stretch from an end,
    // so a run is in the middle only from the start boundary on, and its turns back only up to the
    // end boundary. A turn back past the end boundary starts a new run, so it cannot reject an
    // earlier wobble in the middle.
    let after_start = pts.iter().position(|(_, p)| p.distance(first) > stretch);
    let before_end = pts.iter().rposition(|(_, p)| p.distance(last) > stretch);
    let (Some(after_start), Some(before_end)) = (after_start, before_end) else { return vec![] };
    let in_middle = |(at, _, back): (usize, Point, bool)| at >= after_start && (!back || at <= before_end);
    let mut found = vec![];
    let mut run: Option<Run> = None;
    let mut previous_turn = None;
    for turn in sharp {
        let corner = previous_turn.replace(turn.0);
        let (_, p, back) = turn;
        let end_settles = back && turn.0 >= after_start && turn.0 > before_end;
        match run.as_mut() {
            Some(r) if r.last.distance(p) <= stretch && !end_settles => {
                let (lo, hi) =
                    if r.back { (Point::new(r.lo.x.min(p.x), r.lo.y.min(p.y)), Point::new(r.hi.x.max(p.x), r.hi.y.max(p.y))) } else { (p, p) };
                // A turn back after an ordinary turn starts a fresh candidate once the run is rejected.
                let restart = back && !(r.fits && r.middle) && r.split.is_some();
                if !restart && (!r.fits || lo.distance(hi) <= stretch || (back && r.split.is_none())) {
                    // Without an ordinary turn since the last turn back, an oversized reversal
                    // makes the run a zigzag, which stays as drawn.
                    r.fits = r.fits && lo.distance(hi) <= stretch;
                    (r.lo, r.hi, r.last) = (lo, hi, p);
                    r.add(turn.0, back);
                    if r.back {
                        r.middle &= in_middle(turn);
                    }
                    continue;
                }
                // Close the candidate before starting a run with the preceding sharp turn as its bound.
                found.extend(run.take().and_then(Run::wobble));
            }
            Some(_) => found.extend(run.take().and_then(Run::wobble)),
            None => {}
        }
        let mut r =
            Run { last: p, lo: p, hi: p, corner, back: false, turns: 0, last_back: None, split: None, fits: true, middle: !back || in_middle(turn) };
        r.add(turn.0, back);
        run = Some(r);
    }
    found.extend(run.and_then(Run::wobble));
    found
}

/// A run of sharp turns, each within the stretch of the one before, as [`pause_wobbles`] reads it.
/// Its bounds and `middle` cover the turns from its first turn back onward. Earlier ordinary corners
/// only chain the run and replace its cleanup bound, initially the preceding sharp turn. A turn
/// farther than the stretch from the one before, or a turn back at or after the start boundary but
/// past the end boundary, starts a new run. While the bounds fit, a turn that makes them too large
/// also starts a new run unless it turns back with no ordinary turn since the last turn back; such a
/// turn makes the run unfit, so an uninterrupted zigzag stays as drawn. A turn back after an
/// ordinary turn starts a new run once the run is unfit or outside the middle. Each new run leaves
/// the old one as a wobble candidate and takes the preceding sharp turn as its cleanup bound.
struct Run {
    /// Where its last turn lies.
    last: Point,
    /// The corners of the bounds from its first turn back onward, or its last turn if none turns back.
    lo: Point,
    hi: Point,
    /// Position in the stroke's points of the sharp turn preceding the run, if any, replaced by
    /// each ordinary sharp corner in the run before its first turn back.
    corner: Option<usize>,
    /// Whether one of its turns turns back.
    back: bool,
    /// How many sharp turns the run contains.
    turns: usize,
    /// Where in the stroke's points its last turn back is, if any.
    last_back: Option<usize>,
    /// Where in the stroke's points the first ordinary sharp turn after its last turn back is,
    /// if any. Otherwise `wobble` uses `last_back` when the run has at least two sharp turns.
    split: Option<usize>,
    /// Whether the diagonal of those bounds is at most the stretch, true before any turn back.
    fits: bool,
    /// Whether every turn from the first turn back onward is at or after the start boundary, and
    /// every turn back at or before the end boundary. True before any turn back.
    middle: bool,
}

impl Run {
    /// Notes a turn at `at` in the stroke's points, which turns back when `back`.
    fn add(&mut self, at: usize, back: bool) {
        self.turns += 1;
        if back {
            self.last_back = Some(at);
            (self.back, self.split) = (true, None);
        } else if !self.back {
            self.corner = Some(at);
        } else if self.split.is_none() {
            self.split = Some(at);
        }
    }

    /// Where in the stroke's points to split a run with at least two sharp turns whose bounds fit
    /// and that lies in the middle: the first ordinary sharp turn after its last turn back, or
    /// that last turn back if none follows, paired with its optional cleanup bound ([`Run::corner`]).
    /// A run without a turn back is not a wobble.
    fn wobble(self) -> Option<(usize, Option<usize>)> {
        self.split.or(self.last_back).filter(|_| self.turns >= 2 && self.fits && self.middle).map(|at| (at, self.corner))
    }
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
/// the line. If no point is farther than the stretch, start at the first point when `split` (the
/// part is one of a stroke split at a pause wobble), otherwise leave the part unchanged. The wobble check covers the points from that initial start
/// to the end. An optional `lower_bound`, a position in `pts`, limits where the stretch may start.
/// If it is later than the usual start, the stretch starts there instead. The starting point and all
/// points before it stay as drawn; later points are projected onto the line to the unchanged end.
/// Projected points are kept only when separated by at least [`MIN_STEP`] of the stretch from the
/// previous kept point and the end. If a kept point would leave a final step shorter than a quarter
/// of its preceding step, it and all remaining interior points are removed.
fn settle_last(pts: &mut Vec<(usize, Point)>, by: Settle, lower_bound: Option<usize>, split: bool) {
    let Some(&(last, end)) = pts.last() else { return };
    let near = match pts.iter().rposition(|(_, p)| p.distance(end) > by.stretch) {
        Some(near) => near,
        None if split => 0,
        None => return,
    };
    if !pts.get(near..).is_some_and(wobbles) {
        return;
    }
    let lower_bound = lower_bound.unwrap_or(0);
    let mut from = near.max(lower_bound);
    for i in (near.saturating_sub(MAX_LOOK_BACK).max(lower_bound)..near).rev() {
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
    let mut kept = from + 1;
    // The steps along the line, none so short beside its neighbors that the curve fitted through
    // the points would run past one of them and back.
    let gap = by.stretch * MIN_STEP;
    let mut along = 0.0;
    // Accepted projected points are written back no later than their original index, leaving the
    // unread samples intact.
    for read in from + 1..pts.len() {
        let (i, p) = pts[read];
        let d = (p - start).dot(line) / len;
        if i != last && d >= along + gap && d <= len - gap {
            // The step to the end is at least a quarter of the one before it.
            if (len - d) * 4.0 < d - along {
                break;
            }
            along = d;
            pts[kept] = (i, start + line * (d / len));
            kept += 1;
        }
    }
    pts.truncate(kept);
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

    /// A level line that overshoots its corner by 4 px, turns back to it and goes up 30 px.
    fn overshot_corner() -> Vec<(f64, f64)> {
        let mut pts = level();
        pts.extend([(92.0, 0.0), (94.0, 0.5), (91.0, 0.0), (89.0, 0.0)]);
        pts.extend((1..=10).map(|i| (89.0, -3.0 * f64::from(i))));
        pts
    }

    /// Whether a step of `out` turns back more than 135° from the step before it.
    fn turns_back(out: &[(usize, Point)]) -> bool {
        out.windows(3).any(|w| {
            let (into, step) = (w[1].1 - w[0].1, w[2].1 - w[1].1);
            into.dot(step) < TURN_BACK_COS * into.hypot() * step.hypot()
        })
    }

    /// On every frame of a stroke whose pointer overshot a corner and came back to it before going
    /// on, the line never turns back on itself: not while the pointer waits at the wobble, which
    /// the end settles, and not once it has moved on, when the wobble is in the middle. The same
    /// holds when the pointer turns another corner 6 px after the wobble.
    #[test]
    fn a_pause_wobble_never_turns_back_on_any_frame() {
        let mut turned: Vec<(f64, f64)> = overshot_corner().into_iter().take(level().len() + 6).collect();
        turned.extend((1..=10).map(|i| (89.0 + 3.0 * f64::from(i), -6.0)));
        for pts in [overshot_corner(), turned] {
            for n in 3..=pts.len() {
                let out = settled(&pts[..n]);
                assert!(!turns_back(&out), "{n} points: {out:?}");
            }
        }
    }

    /// Resuming the original direction keeps the wobble settled through the handoff and preserves the resumed line.
    #[test]
    fn a_pause_wobble_stays_settled_when_the_pointer_resumes_its_original_direction() {
        let mut pts = level();
        pts.extend([(92.0, 0.0), (94.0, 0.0), (89.0, 1.0)]);
        let resume = pts.len() - 1;
        pts.extend((1..=12).map(|i| (89.0 + 3.0 * f64::from(i), 1.0)));
        for n in 3..=pts.len() {
            let out = settled(&pts[..n]);
            assert!(!turns_back(&out), "{n} points: {out:?}");
        }
        let out = settled(&pts);
        assert!(out.len() > 30, "{out:?}");
        assert!(out.iter().take_while(|(i, _)| *i < resume).all(|(_, p)| p.x <= pts[resume].0), "{out:?}");
        for (i, &(x, y)) in pts.iter().enumerate().skip(resume) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A pointer that turns back again near the end of the line, right after a wobble the line has
    /// moved on from, leaves no turn back on any frame.
    #[test]
    fn a_turn_back_at_the_end_after_a_pause_wobble_never_turns_back() {
        let mut pts = level();
        pts.extend([(93.0, 0.0), (96.5, 0.0), (94.0, 0.0), (91.5, 0.0), (89.0, 0.0), (89.0, -2.0), (89.0, 0.0), (89.0, 2.0), (89.0, 4.0)]);
        pts.extend((1..=10).map(|i| (89.0, 4.0 + 3.0 * f64::from(i))));
        for n in 3..=pts.len() {
            let out = settled(&pts[..n]);
            assert!(!turns_back(&out), "{n} points: {out:?}");
        }
    }

    /// Two nearby pauses stay settled on every frame, and the line from the last split stays as drawn.
    #[test]
    fn two_pause_wobbles_stay_settled_when_the_part_between_splits_is_short() {
        let mut pts = level();
        pts.extend([92.0, 94.0, 92.0, 90.0, 89.0, 91.0, 94.0, 97.0, 100.0, 103.0, 100.5, 98.0, 95.5].map(|x| (x, 0.0)));
        let last_split = pts.len() - 1;
        pts.extend((1..=12).map(|i| (95.5 + 3.0 * f64::from(i), 0.0)));
        for n in 1..=pts.len() {
            let out = settled(&pts[..n]);
            assert!(!turns_back(&out), "{n} points: {out:?}");
        }
        let out = settled(&pts);
        for (i, &(x, y)) in pts.iter().enumerate().skip(last_split) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// Two nearby pauses whose combined bounds exceed the stretch stay settled on every frame and preserve the final exit.
    #[test]
    fn a_completed_pause_stays_settled_when_a_second_wobble_exceeds_its_bounds() {
        let mut pts = level();
        pts.extend([(92.0, 0.0), (94.0, 0.0), (92.0, 0.0), (90.0, 0.0), (89.0, 0.0)]);
        pts.extend([(89.0, -2.0), (89.0, -4.0), (89.0, -7.0), (89.0, -5.0), (89.0, -3.0)]);
        let exit = pts.len() - 1;
        pts.extend((1..=12).map(|i| (89.0 + 3.0 * f64::from(i), -3.0)));
        for n in 1..=pts.len() {
            let out = settled(&pts[..n]);
            assert!(!turns_back(&out), "{n} points: {out:?}");
        }
        let out = settled(&pts);
        for (i, &(x, y)) in pts.iter().enumerate().skip(exit) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// Once the pointer has moved on, the overshoot goes, the corner the pointer turned at stays
    /// where it was drawn, and so do the line before the wobble and the line after it.
    #[test]
    fn a_pause_wobble_in_the_middle_keeps_its_corner() {
        let pts = overshot_corner();
        let out = settled(&pts);
        let corner = level().len() + 3;
        assert!(out.len() > 30, "{out:?}");
        assert!(out.iter().all(|(_, p)| p.x <= 89.0 + 1e-9), "{out:?}");
        for (i, &(x, y)) in pts.iter().enumerate().filter(|(i, _)| *i < level().len() - 4 || *i >= corner) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A nearby ordinary corner does not hide a pause wobble. The corner at (90, 0), every lead-in
    /// point before it and every point from the wobble's exit onward stay as drawn.
    #[test]
    fn a_pause_wobble_after_a_nearby_corner_never_turns_back() {
        let mut pts: Vec<(f64, f64)> = (0..=30).map(|i| (90.0, 3.0 * f64::from(i) - 90.0)).collect();
        pts.extend([(92.0, 0.0), (94.0, 0.0), (97.0, 0.0)]);
        pts.extend((1..=3).map(|i| (97.0 - 2.0 * f64::from(i), 4.0 * f64::from(i) / 3.0)));
        let exit = pts.len() - 1;
        pts.extend((1..=12).map(|i| (91.0 + 2.0 * f64::from(i), 4.0 + 2.0 * f64::from(i))));
        let out = settled(&pts);
        assert!(!turns_back(&out), "{out:?}");
        for (i, &(x, y)) in pts.iter().enumerate().filter(|(i, _)| *i <= 30 || *i >= exit) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A corner outside the wobble's run keeps its lead-in intact while the reversal goes and the exit stays.
    #[test]
    fn a_pause_wobble_keeps_the_sharp_corner_before_its_run() {
        let mut pts: Vec<(f64, f64)> = (0..=12).map(|i| (0.0, 3.0 * f64::from(i) - 36.0)).collect();
        let corner = pts.len() - 1;
        pts.extend([(2.0, 0.0), (4.0, 0.0), (6.0, 0.0), (8.0, 0.0), (10.0, 0.0), (8.0, 0.0), (6.0, 0.0), (3.0, 0.0)]);
        let exit = pts.len() - 1;
        pts.extend((1..=12).map(|i| (3.0, 3.0 * f64::from(i))));
        let out = settled(&pts);
        assert!(!turns_back(&out), "{out:?}");
        for (i, &(x, y)) in pts.iter().enumerate().filter(|(i, _)| *i <= corner || *i >= exit) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A corner inside the starting stretch does not hide an interior wobble, and its exit leg stays as drawn.
    #[test]
    fn a_pause_wobble_after_a_corner_inside_the_starting_stretch_never_turns_back() {
        let mut pts = vec![(0.0, 0.0), (0.0, 2.0), (0.0, 4.0), (0.0, 6.0), (0.0, 7.0), (2.0, 7.0), (4.0, 7.0), (7.0, 7.0), (5.0, 7.0)];
        let exit = pts.len() - 1;
        pts.extend((1..=10).map(|i| (5.0, 7.0 + 3.0 * f64::from(i))));
        let out = settled(&pts);
        assert!(!turns_back(&out), "{out:?}");
        for (i, &(x, y)) in pts.iter().enumerate().skip(exit) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A pause after a long zigzag settles on every frame while the zigzag and final leg stay drawn.
    #[test]
    fn a_pause_after_a_long_zigzag_starts_a_fresh_candidate() {
        let mut pts = level();
        let zigzag = pts.len() - 1;
        pts.extend((1..=20).map(|i| (90.0 + 0.5 * f64::from(i), if i % 2 == 1 { 2.0 } else { 0.0 })));
        let corner = pts.len() - 1;
        pts.extend([102.0, 104.0, 106.0, 104.0, 102.0].map(|x| (x, 0.0)));
        let exit = pts.len() - 1;
        pts.extend((1..=12).map(|i| (102.0, -3.0 * f64::from(i))));
        for n in 1..=pts.len() {
            let out: Vec<_> = settled(&pts[..n]).into_iter().filter(|(i, _)| *i >= corner).collect();
            assert!(!turns_back(&out), "{n} points after the zigzag: {out:?}");
        }
        let out = settled(&pts);
        for (i, &(x, y)) in pts.iter().enumerate().filter(|(i, _)| (zigzag..=corner).contains(i) || *i >= exit) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A second corner drawn 3 px after the one the pointer turned at, inside the stretch, stays
    /// where it was drawn with every point after it, while the overshoot goes.
    #[test]
    fn a_second_corner_after_a_pause_wobble_stays() {
        let mut pts: Vec<(f64, f64)> = overshot_corner().into_iter().take(level().len() + 5).collect();
        pts.extend((1..=10).map(|i| (89.0 + 3.0 * f64::from(i), -3.0)));
        let out = settled(&pts);
        assert!(out.len() > 30, "{out:?}");
        assert!(out.iter().take_while(|(i, _)| *i < level().len() + 3).all(|(_, p)| p.x <= 89.0 + 1e-9), "{out:?}");
        for (i, &(x, y)) in pts.iter().enumerate().skip(level().len() + 3) {
            assert!(out.contains(&(i, Point::new(x, y))), "{i}: {out:?}");
        }
    }

    /// A sharp turn alone, a step of two right angles, a zigzag that turns back at every tooth but
    /// runs longer than the stretch, and a hook of two sharp turns that never turns back are kept as
    /// drawn in the middle of a line.
    #[test]
    fn sharp_turns_that_are_not_a_pause_wobble_stay() {
        let back: Vec<(f64, f64)> = (1..=12).map(|i| (90.0 - 3.0 * f64::from(i), 2.0 * f64::from(i))).collect();
        let mut step: Vec<(f64, f64)> = vec![(90.0, -3.0), (90.0, -6.0)];
        step.extend((1..=10).map(|i| (90.0 + 3.0 * f64::from(i), -6.0)));
        let mut zigzag: Vec<(f64, f64)> = (1..=12).map(|i| (90.0 + 2.0 * f64::from(i), if i % 2 == 1 { 6.0 } else { 0.0 })).collect();
        zigzag.extend((1..=10).map(|i| (114.0 + 3.0 * f64::from(i), 0.0)));
        // Two turns of 120°, 6 px apart, neither of which turns back.
        let rise = 3f64.sqrt();
        let mut hook: Vec<(f64, f64)> = (1..=3).map(|i| (90.0 - f64::from(i), rise * f64::from(i))).collect();
        hook.extend((1..=12).map(|i| (87.0 - f64::from(i), rise * f64::from(3 - i))));
        for shape in [back, step, zigzag, hook] {
            let mut pts = level();
            pts.extend(shape);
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
