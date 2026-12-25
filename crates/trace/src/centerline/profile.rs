//! Create Strokes with Variable Width: how wide a line's ink is along each of its runs.
//!
//! The widths measured across a run are noisy (on hard pixels a slanted line's measured width steps by
//! up to a pixel) and say nothing of the line close to its ends and junctions, where the row or
//! column measured crosses a cap or another run. The profile leaves those out and reads the width
//! anywhere on the run from a weighted straight-line fit to the measurements around it, which
//! follows a taper exactly.

use craft_geom::{Point, SubPath};
use kurbo::ParamCurve;

/// The least width (px) a profile gives a line, as for a line of one width.
const LEAST_WIDTH: f64 = 0.25;
/// The least a run's width changes along it (px) to be written as a profile, where its edges are
/// anti-aliased and where they are hard (a slanted line of one width then has a pixel more in some
/// columns than in others), and the least as a share of its widest point.
const LEAST_CHANGE: f64 = 0.5;
const LEAST_HARD_CHANGE: f64 = 1.25;
const LEAST_SHARE: f64 = 0.15;
/// How far along the run (px) the measurements around a point count: one and a half times the
/// run's middle width, within these limits.
const REACH: (f64, f64) = (6.0, 64.0);
/// The fewest measurements that tell how a run's width changes.
const LEAST_MEASURED: usize = 5;
/// The most measurements used at one point (only a long gap in them has more within its reach).
const MOST_AROUND: usize = 256;
/// How finely (px) the fitted path is sampled to place the measurements along it, and about the
/// most samples taken: a path too long for them is sampled more coarsely.
const SPACING: f64 = 0.5;
const MOST_SAMPLES: f64 = 4e6;

/// One end of a run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum End {
    /// The line ends here.
    Free,
    /// The run meets others, or the area it was cut from. This is the radius (px) of the largest
    /// disc of ink there.
    Joined(f64),
}

/// The width along one run, by distance (px) along its points.
pub(super) struct Profile {
    /// (Distance, width) of the measurements kept, in order. On a ring they go on for a turn before
    /// its start and after its end.
    kept: Vec<(f64, f64)>,
    /// The distances the measurements are kept between.
    span: (f64, f64),
    joined: [bool; 2],
    /// The width of the largest disc of ink before and after the measurements kept.
    discs: [f64; 2],
    reach: f64,
}

/// The distance along `pts` of each of them.
pub(super) fn distances(pts: &[Point]) -> Vec<f64> {
    let mut along = 0.0;
    let mut last = pts.first().copied();
    pts.iter()
        .map(|&p| {
            along += last.replace(p).map_or(0.0, |l| l.distance(p));
            along
        })
        .collect()
}

/// How much of the end of a run says nothing of its width, from (distance from the end, width) of
/// its measurements in order from that end. A cap is as long as half the line's width, and the
/// skeleton of a flat end turns to one of its corners from about that far back. A pointed end is
/// thin, so little of it is left out.
fn cap(mut measured: impl Iterator<Item = (f64, f64)>, end: End) -> f64 {
    let least = match end {
        End::Free => 0.0,
        End::Joined(r) => 1.5 * r + 1.0,
    };
    measured.find(|&(s, w)| s >= least && s >= 0.75 * w + 1.0).map_or(f64::INFINITY, |(s, _)| s)
}

impl Profile {
    /// The profile of the run through `pts`, whose width was measured at some of them. `None` for a
    /// run as wide everywhere, as far as measurements of this kind (`hard`: of edges without
    /// anti-aliasing) tell. `discs` are the radii of the largest discs of ink at the points.
    pub(super) fn read(pts: &[Point], (measured, discs): (&[Option<f64>], &[f64]), closed: bool, ends: [End; 2], hard: bool) -> Option<Self> {
        let along = distances(pts);
        let mut length = *along.last()?;
        if closed {
            length += pts.first()?.distance(*pts.last()?);
        }
        let all: Vec<(f64, f64)> = along.iter().zip(measured).filter_map(|(&s, w)| Some((s, (*w)?))).collect();
        // A lone odd measurement gives way to the ones beside it.
        let all: Vec<(f64, f64)> = (0..all.len())
            .map(|i| {
                let k = 2.min(i).min(all.len() - 1 - i);
                let mut near: Vec<f64> = all[i - k..=i + k].iter().map(|m| m.1).collect();
                near.sort_by(f64::total_cmp);
                (all[i].0, near[k])
            })
            .collect();
        let (from, to) = if closed {
            (0.0, length)
        } else {
            let back = all.iter().rev().map(|&(s, w)| (length - s, w));
            (cap(all.iter().copied(), ends[0]), length - cap(back, ends[1]))
        };
        let mut kept: Vec<(f64, f64)> = all.into_iter().filter(|m| (from..=to).contains(&m.0)).collect();
        let (first, last) = (kept.first()?.0, kept.last()?.0);
        if kept.len() < LEAST_MEASURED {
            return None;
        }
        let mut widths: Vec<f64> = kept.iter().map(|m| m.1).collect();
        widths.sort_by(f64::total_cmp);
        let middle = widths[widths.len() / 2];
        if !closed && last - first < middle {
            return None;
        }
        let reach = (1.5 * middle).clamp(REACH.0, REACH.1);
        if closed {
            let turns = [-length, 0.0, length];
            kept = turns.into_iter().flat_map(|turn| kept.iter().map(move |&(s, w)| (s + turn, w))).collect();
        }
        let joined = ends.map(|end| end != End::Free);
        // (A disc's radius reaches to the center of the first pixel off the line.)
        let widest = |end: &dyn Fn(f64) -> bool| along.iter().zip(discs).filter(|(s, _)| end(**s)).map(|(_, &r)| 2.0 * r - 0.5).fold(0.0, f64::max);
        let discs = [widest(&|s| s < first), widest(&|s| s > last)];
        let profile = Self { kept, span: if closed { (0.0, length) } else { (first, last) }, joined, discs, reach };
        let (lo, hi) = along
            .iter()
            .filter(|s| (first..=last).contains(s))
            .map(|&s| profile.at(s))
            .fold((f64::MAX, 0.0f64), |(lo, hi), w| (lo.min(w), hi.max(w)));
        let least = if hard { LEAST_HARD_CHANGE } else { LEAST_CHANGE };
        (hi - lo >= least.max(LEAST_SHARE * hi)).then_some(profile)
    }

    /// The measurements that count at distance `near` along the run, as (distance, width, how many
    /// measurements it stands for), and how far from `near` they do.
    fn around(&self, near: f64) -> (impl Iterator<Item = (f64, f64, f64)>, f64) {
        let window = |reach: f64| {
            let lo = self.kept.partition_point(|m| m.0 <= near - reach);
            let hi = self.kept.partition_point(|m| m.0 < near + reach);
            (lo.min(hi), hi)
        };
        let mut reach = self.reach;
        let (mut lo, mut hi) = window(reach);
        // Where nothing could be measured for a while, the measurements on both sides of the gap.
        while hi - lo < LEAST_MEASURED && hi - lo < self.kept.len() {
            reach *= 2.0;
            (lo, hi) = window(reach);
        }
        // (Evenly spaced ones when there are many: a long gap would otherwise take as many as it is
        // long at each of its points. Each side counts from the point on, so that the few on one side
        // are not passed over for the many on the other.)
        let here = self.kept.partition_point(|m| m.0 < near).clamp(lo, hi);
        let step = |many: usize| many.div_ceil(MOST_AROUND / 2).max(1);
        let (back, on) = (step(here - lo), step(hi - here));
        let before = self.kept[lo..here].iter().rev().step_by(back).map(move |m| (m.0, m.1, back as f64));
        let after = self.kept[here..hi].iter().step_by(on).map(move |m| (m.0, m.1, on as f64));
        (before.chain(after), reach)
    }

    /// The width at distance `s` along the run, which may lie a little past either end. Past the
    /// last measurement a taper goes on to a free end, no wider than the ink there, and a joined
    /// end stays as wide.
    pub(super) fn at(&self, s: f64) -> f64 {
        let (from, to) = self.span;
        let near = s.clamp(from, to);
        let s = if (s < from && self.joined[0]) || (s > to && self.joined[1]) { near } else { s };
        let (around, reach) = self.around(near);
        let (mut n, mut x, mut y, mut xx, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        let (mut lo, mut hi) = (f64::MAX, LEAST_WIDTH);
        for (at, w, many) in around {
            let d = at - near;
            let weight = many * (1.0 - (d.abs() / reach).powi(3)).max(0.0).powi(3);
            n += weight;
            x += weight * d;
            y += weight * w;
            xx += weight * d * d;
            xy += weight * d * w;
            (lo, hi) = (lo.min(w), hi.max(w));
        }
        if n <= 0.0 {
            return hi;
        }
        let spread = n * xx - x * x;
        let slope = if spread > 1e-9 * n * n { (n * xy - x * y) / spread } else { 0.0 };
        let level = (y - slope * x) / n + slope * (s - near);
        let least = if s == near { lo } else { LEAST_WIDTH };
        if s != near {
            hi = hi.max(self.discs[usize::from(s > near)]);
        }
        level.clamp(least.clamp(LEAST_WIDTH, hi), hi)
    }

    /// The run's widest point (px), and its width along the path `fitted` to its points `pts` as
    /// (position 0..1 along the path, factor of the widest). `along` holds the distance to ask
    /// the width at for each point.
    pub(super) fn follow(&self, pts: &[Point], along: &[f64], fitted: &SubPath) -> Option<(f64, Vec<(f64, f64)>)> {
        let (samples, length) = sampled(fitted)?;
        let n = pts.len();
        let distance = |i: usize| pts[i].distance(samples[0].1);
        // A ring's fit starts at any of its points and goes either way round.
        let start = if fitted.closed { (0..n).min_by(|&i, &j| distance(i).total_cmp(&distance(j)))? } else { 0 };
        let turned = fitted.closed && area(pts.iter().copied()) * area(samples.iter().map(|s| s.1)) < 0.0;
        let order = (0..n).map(|k| if turned { (start + n - k) % n } else { (start + k) % n });
        let mut out: Vec<(f64, f64)> = Vec::with_capacity(n + 1);
        let (mut at, mut last) = (0, *pts.get(start)?);
        for i in order {
            let p = pts[i];
            at = nearest_ahead(&samples, at, p, last.distance(p));
            last = p;
            let t = samples[at].0 / length;
            if out.last().is_none_or(|l| t > l.0 + 1e-6) {
                out.push((t, self.at(*along.get(i)?)));
            }
        }
        let first = out.first_mut()?;
        first.0 = 0.0;
        let last = if fitted.closed { first.1 } else { self.at(*along.last()?) };
        out.retain(|m| m.0 < 1.0 - 1e-6);
        out.push((1.0, last));
        let widest = out.iter().map(|m| m.1).fold(LEAST_WIDTH, f64::max);
        for m in &mut out {
            m.1 /= widest;
        }
        Some((widest, out))
    }
}

/// The sample nearest to `p` from the sample `at` on, no farther along the path than the points are,
/// `p` lying `moved` px from the point before it. The next sample always counts, however far on it is.
fn nearest_ahead(samples: &[(f64, Point)], at: usize, p: Point, moved: f64) -> usize {
    let Some(ahead) = samples.get(at..) else { return at };
    let limit = ahead.first().map_or(0.0, |s| s.0) + 2.0 * moved + 4.0 * SPACING;
    let ahead = ahead.iter().enumerate().take_while(|(k, s)| *k <= 1 || s.0 <= limit).map(|(k, s)| (k, s.1.distance(p)));
    at + ahead.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |(k, _)| k)
}

/// Points along `path` at most [`SPACING`] apart (farther on a path that takes more than
/// [`MOST_SAMPLES`] of them), each with its distance from the start, and the path's length. `None`
/// for a path without length.
fn sampled(path: &SubPath) -> Option<(Vec<(f64, Point)>, f64)> {
    let mut last = path.anchors.first()?.p;
    let mut along = 0.0;
    let mut out = vec![(0.0, last)];
    let hull = |i: usize| {
        let c = path.segment(i);
        c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3)
    };
    // (A cubic runs at up to three times its even speed.)
    let spacing = SPACING.max(3.0 * (0..path.segment_count()).map(hull).sum::<f64>() / MOST_SAMPLES);
    for i in 0..path.segment_count() {
        let c = path.segment(i);
        let steps = (3.0 * hull(i) / spacing).ceil().clamp(1.0, MOST_SAMPLES) as usize;
        for k in 1..=steps {
            let p = c.eval(k as f64 / steps as f64);
            along += last.distance(p);
            last = p;
            out.push((along, p));
        }
    }
    (along.is_finite() && along > 0.0).then_some((out, along))
}

/// Twice the signed area of the closed outline `pts`.
fn area(pts: impl Iterator<Item = Point> + Clone) -> f64 {
    pts.clone().zip(pts.cycle().skip(1)).map(|(a, b)| a.to_vec2().cross(b.to_vec2())).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(n: usize) -> Vec<Point> {
        (0..n).map(|i| Point::new(i as f64, 0.0)).collect()
    }

    fn read(widths: &[f64], ends: [End; 2]) -> Option<Profile> {
        let measured: Vec<_> = widths.iter().map(|&w| Some(w)).collect();
        let discs: Vec<f64> = widths.iter().map(|w| w / 2.0).collect();
        Profile::read(&line(widths.len()), (&measured, &discs), false, ends, false)
    }

    #[test]
    fn a_taper_is_followed_past_the_measurements_at_a_free_end_only() {
        // Wider by a tenth of a pixel for each pixel along, with nothing but caps at the ends.
        let widths: Vec<f64> = (0..100).map(|i| 2.0 + 0.1 * f64::from(i)).collect();
        let free = read(&widths, [End::Free; 2]).unwrap();
        for s in [0.0, 20.0, 50.5, 80.0] {
            assert!((free.at(s) - (2.0 + 0.1 * s)).abs() < 0.01, "{s}: {}", free.at(s));
        }
        // A joined end keeps the width it has outside the junction's disc (1.5 × 10 + 1 px).
        let joined = read(&widths, [End::Joined(10.0), End::Free]).unwrap();
        assert!((joined.at(0.0) - joined.at(16.0)).abs() < 1e-9 && (joined.at(0.0) - 3.6).abs() < 0.15, "{}", joined.at(0.0));
        // The far end never gets wider than the ink near it: a disc of 11.9 px, half a pixel past its edge.
        assert!((free.at(120.0) - 11.4).abs() < 0.01, "{}", free.at(120.0));
    }

    #[test]
    fn an_even_or_unmeasured_run_has_no_profile() {
        assert!(read(&[4.0; 60], [End::Free; 2]).is_none());
        // One pixel of noise on a line of one width.
        let noisy: Vec<f64> = (0..60).map(|i| if i % 3 == 0 { 4.5 } else { 4.0 }).collect();
        assert!(read(&noisy, [End::Free; 2]).is_none());
        // A single odd measurement.
        let mut odd = vec![4.0; 60];
        odd[30] = 12.0;
        assert!(read(&odd, [End::Free; 2]).is_none());
        // Too short: every measurement is in a cap.
        assert!(read(&[3.0, 5.0, 8.0], [End::Free; 2]).is_none());
        assert!(read(&[], [End::Free; 2]).is_none());
        assert!(Profile::read(&line(60), (&[None; 60], &[2.0; 60]), false, [End::Free; 2], false).is_none());
    }

    #[test]
    fn a_gap_in_the_measurements_is_bridged() {
        let measured: Vec<_> = (0..120).map(|i| (!(40..80).contains(&i)).then_some(2.0 + 0.1 * f64::from(i))).collect();
        let profile = Profile::read(&line(120), (&measured, &[2.0; 120]), false, [End::Free; 2], false).unwrap();
        assert!((profile.at(60.0) - 8.0).abs() < 0.2, "{}", profile.at(60.0));
    }

    fn measured_at(kept: Vec<(f64, f64)>) -> Profile {
        let span = (kept[0].0, kept[kept.len() - 1].0);
        Profile { kept, span, joined: [false; 2], discs: [0.0; 2], reach: REACH.0 }
    }

    #[test]
    fn a_long_gap_is_bridged_with_few_measurements_at_each_point() {
        let before = (0..=1000).map(|i| (f64::from(i), 2.0));
        let after = (101_000..=102_000).map(|i| (f64::from(i), 6.0));
        let profile = measured_at(before.chain(after).collect());
        for i in 0..=200 {
            let s = 1000.0 + 500.0 * f64::from(i);
            let used = profile.around(s).0.count();
            assert!((LEAST_MEASURED..=MOST_AROUND).contains(&used), "{used} measurements at {s}");
        }
        let around: Vec<_> = profile.around(51_000.0).0.collect();
        assert!(around[0].0 <= 1000.0 && around[around.len() - 1].0 >= 101_000.0, "both sides: {around:?}");
        assert!((profile.at(51_000.0) - 4.0).abs() < 0.1, "{}", profile.at(51_000.0));
    }

    #[test]
    fn the_few_measurements_past_a_long_gap_count_at_each_point() {
        let before = (0..=1000).map(|i| (f64::from(i), 2.0));
        let profile = measured_at(before.chain([(6000.0, 6.0), (6001.0, 6.0)]).collect());
        for i in 3450..=3550 {
            let width = profile.at(f64::from(i));
            assert!((3.5..4.5).contains(&width), "{width} at {i}");
        }
    }

    #[test]
    fn a_long_straight_line_keeps_the_width_in_its_middle() {
        // 600,000 px long, 2 px wide at its ends and 10 in the middle.
        let length = 600_000.0;
        let width = |s: f64| 10.0 - 8.0 * (s - length / 2.0).abs() / (length / 2.0);
        let profile = measured_at((0..=60).map(|i| 10_000.0 * f64::from(i)).map(|s| (s, width(s))).collect());
        let pts: Vec<Point> = (0..=300_000).map(|i| Point::new(2.0 * f64::from(i), 0.0)).collect();
        let (from, to) = (pts[0], pts[pts.len() - 1]);
        let fitted = crate::fit::subpath(&[[from, from, to, to]], false).unwrap();
        let (widest, widths) = profile.follow(&pts, &distances(&pts), &fitted).unwrap();
        assert!((widest - 10.0).abs() < 0.5, "{widest}");
        assert!(widths.iter().any(|m| (m.0 - 0.5).abs() < 0.01 && m.1 > 0.95), "{} positions, none wide in the middle", widths.len());
        assert!(widths[0].1 < 0.3 && widths[widths.len() - 1].1 < 0.3, "{:?} … {:?}", widths[0], widths[widths.len() - 1]);
    }

    #[test]
    fn points_closer_than_the_samples_still_move_along_them() {
        let samples: Vec<(f64, Point)> = (0..=100).map(|i| 6.0 * f64::from(i)).map(|s| (s, Point::new(s, 0.0))).collect();
        let mut at = 0;
        for i in 0..=600 {
            let p = Point::new(f64::from(i), 0.0);
            at = nearest_ahead(&samples, at, p, 1.0);
            assert!(samples[at].1.distance(p) <= 3.0, "sample {at} for {p:?}");
        }
        assert_eq!(at, 100);
    }

    #[test]
    fn only_a_corner_at_an_end_is_a_turn() {
        use super::super::turned;
        // Discs that grow by `rate` px along the run, from half a pixel to `widest`.
        let run = |rate: f64, widest: f64| (0..200).map(f64::from).map(move |s| (s, (0.5 + rate * s).min(widest)));
        // To the corner of a wide line it is 35 px, and the direction is clear just past it.
        let corner = turned(run(0.5, 18.0));
        assert!((35..=40).contains(&corner), "{corner} points");
        // A long taper to a point, and a line as wide up to its end.
        assert_eq!(turned(run(0.25, 15.0)), 0);
        assert_eq!(turned(run(0.0, 15.0)), 0);
    }

    #[test]
    fn soft_and_hard_runs_of_one_line_are_told_apart() {
        use super::super::{Grid, Ink, Reading, Shape, graph, read_ink};
        // Two bars: one with sharp edges, and one with half a pixel of ink more along each side.
        let shade = |y: u32| match y {
            8..13 | 25..29 => 0,
            24 | 29 => 128,
            _ => 255,
        };
        let img = crate::Raster::from_fn(100, 40, |_, y| [shade(y), shade(y), shade(y), 255]);
        let line: Vec<usize> = (0..100 * 40).filter(|i| shade((i / 100) as u32) == 0).collect();
        let g = Grid::from_component(&line, 100).unwrap();
        let dist: Vec<f32> = g.on.iter().map(|&on| f32::from(u8::from(on))).collect();
        let run = |y: f64, disc: f64, n: usize| graph::Branch {
            pts: (0..n).map(|x| Point::new(x as f64 + 20.5, y)).collect(),
            d: vec![disc; n],
            ends: [None; 2],
            closed: false,
        };
        let ink = Ink { img: &img, color: [0.0; 3], reach: 8 };
        let shape = Shape { g: &g, dist: &dist, most: 12.0 };
        let mut runs = [run(10.5, 3.0, 60), run(27.5, 2.0, 60), run(10.5, 3.0, 10)];
        let Reading { measured, steps, .. } = read_ink(&mut runs, &[], &ink, Some(&shape)).unwrap();
        assert_eq!(measured.iter().flatten().flatten().count(), 130, "{measured:?}");
        // (The last run is too short to tell: it goes by all of them, nearly half of them soft.)
        assert_eq!(steps, [true, false, false]);
    }
}
