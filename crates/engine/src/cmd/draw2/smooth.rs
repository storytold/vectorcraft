use std::collections::HashMap;

use craft_pathops::addons::pathtools as pt;
#[cfg(test)]
use craft_pathops::start_nearest;
use kurbo::ParamCurveCurvature;

use super::common::{dist_to_polyline, ids_json, path_mut, path_of, points_param, poly_bounds, ranged, subpath_len, target_paths};
use super::{
    Anchor, BezPath, CubicBez, NodeId, ParamCurve, ParamCurveNearest, PathData, Point, Rect, Result, Session, SimplifyOptions, SubPath, Value, bad,
    json, number_or, po,
};

// ---------- Smooth ----------

/// The spread (points) of the Gaussian the Smooth tool smooths a path along its length with before
/// refitting it, at the default Smoothness ([`SMOOTH_SMOOTHNESS`]) and a Fidelity of
/// [`SPREAD_FIDELITY`], as a share of the tool's reach: a third, so each point is averaged with the
/// stretch of path within the reach on either side of it ([`smooth_spread`]). VectorCraft's own value.
const SMOOTH_SPREAD: f64 = 1.0 / 3.0;

/// The Fidelity that smooths with a spread of [`SMOOTH_SPREAD`], as a share of the tool's reach: 2.5 px
/// with the tool's reach of 12 px. VectorCraft's own value.
const SPREAD_FIDELITY: f64 = 2.5 / 12.0;

/// How many times [`SPREAD_FIDELITY`] the Fidelity is when the spread stops growing: 20 px with the
/// tool's reach of 12 px, the smooth end of the Fidelity slider. VectorCraft's own value.
const SPREAD_FIDELITY_MAX: f64 = 8.0;

/// The spread (points) `path.smoothRegion` smooths a path with before refitting it, for a reach of
/// `radius`, a Fidelity of `tol` points and a Smoothness of `smoothness` percent. Above
/// [`SPREAD_FIDELITY`] it grows with the square root of the Fidelity, up to [`SPREAD_FIDELITY_MAX`]
/// times it. It is in proportion to the Smoothness, from none at 0% to twice the default's at 100%.
/// With the Fidelity, the reach and the path scaled alike, so is the spread, so a drag smooths as much
/// on screen at any zoom.
fn smooth_spread(radius: f64, tol: f64, smoothness: f64) -> f64 {
    let strength = (tol / (radius * SPREAD_FIDELITY)).clamp(1.0, SPREAD_FIDELITY_MAX).sqrt();
    radius * SMOOTH_SPREAD * strength * smoothness / SMOOTH_SMOOTHNESS
}

/// How many times the Fidelity the refit of a stretch with few anchors may run from the smoothed path,
/// tried in order after the Fidelity itself ([`Refit::tries`]). VectorCraft's own value.
const WIDER_TRIES: [f64; 2] = [2.0, 4.0];

/// How one Smooth drag refits the path under it.
#[derive(Clone, Copy, Debug)]
struct Refit {
    /// The farthest the refit runs from the smoothed path (points).
    tol: f64,
    /// The spread of the Gaussian the path is smoothed with first (points), none at 0.
    sigma: f64,
    /// Whether the refit also stays within twice the distance the smoothing moved the path.
    close: bool,
}

impl Refit {
    /// The refit for a reach of `radius`, a Fidelity of `tol` points and a Smoothness of `smoothness`
    /// percent. Up to [`SPREAD_FIDELITY`] it stays close to the path the smoothing moved, so drags
    /// repeated over one place do not drift from it; above it the Fidelity alone limits the refit.
    fn new(radius: f64, tol: f64, smoothness: f64) -> Self {
        let close = tol <= radius * SPREAD_FIDELITY * (1.0 + 1e-9);
        Self { tol, sigma: smooth_spread(radius, tol, smoothness), close }
    }

    /// The refits tried in order until one is used: this one, then the [`WIDER_TRIES`], which are tried
    /// only on a stretch with a wide corner ([`has_wide_corner`]) and used only where they straighten out
    /// a turn ([`LEAST_TURN`]). At the default Fidelity a polygon's wide
    /// corners need more room than the Fidelity to become one curve with no more anchors. With no
    /// smoothing (a Smoothness of 0) only this one is tried, so the refit stays within the Fidelity.
    fn tries(self) -> impl Iterator<Item = (Self, bool)> {
        let wider = if self.sigma > 0.0 { &WIDER_TRIES[..] } else { &[] };
        std::iter::once((self, false)).chain(wider.iter().map(move |&k| (Self { tol: self.tol * k, close: false, ..self }, true)))
    }
}

/// The Smoothness (percent) `path.smoothRegion` smooths with when the drag leaves it out. VectorCraft's
/// own value.
const SMOOTH_SMOOTHNESS: f64 = 50.0;

/// The degrees by which a path must turn at an anchor, and over the tool's reach and twice its reach
/// on either side of it, for the Smooth tool to keep the anchor as a corner ([`smooth_corners`]): a
/// turn of more than 57.5°, an angle inside the corner of less than 122.5°. VectorCraft's own value,
/// the same on every drag and at any Fidelity.
const SMOOTH_CORNER_DEG: f64 = 57.5;

/// Most pieces a curved segment is cut into evenly, and most more pieces near each of its ends, to
/// measure lengths along it in [`smooth_corners`].
const CORNER_PIECES: usize = 64;

/// The control polygon's length of `c`, which is at least its length.
fn polygon_len(c: CubicBez) -> f64 {
    c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3)
}

/// The places (0 to 1, in order, without 0 and with 1) on the curved segment `c` that
/// [`smooth_corners`] measures it at: up to [`CORNER_PIECES`] evenly spaced, and near each end, over
/// a stretch at least three times `reach` long where the segment is that long, up to as many more
/// that are no more than `reach` / 8 apart along the control polygon, and as many again in each
/// stretch twice as long after it until the pieces reach three times `reach`. The turns over `reach` and
/// twice `reach` from an anchor are then measured along the curve however long the segment is.
fn corner_places(c: CubicBez, reach: f64) -> Vec<f64> {
    let piece = reach / 8.0;
    let pieces = |len: f64| if piece > 0.0 { (len / piece).ceil().clamp(1.0, CORNER_PIECES as f64) as usize } else { 1 };
    let k = pieces(polygon_len(c)).max(4);
    let mut places: Vec<f64> = (1..=k).map(|j| j as f64 / k as f64).collect();
    if piece > 0.0 {
        for from_start in [true, false] {
            // The stretch from the end: halved until its control polygon is at most six reaches long.
            let first = 1.0 / k as f64;
            let mut t = first;
            let part = |t: f64| if from_start { c.subsegment(0.0..t) } else { c.subsegment(1.0 - t..1.0) };
            for _ in 0..60 {
                if polygon_len(part(t)) <= 6.0 * reach {
                    break;
                }
                t /= 2.0;
            }
            let side = |u: f64| if from_start { u } else { 1.0 - u };
            let m = pieces(polygon_len(part(t)));
            let mut fine: Vec<f64> = (1..=m).map(|j| t * j as f64 / m as f64).collect();
            // Then the stretches twice as long in turn, cut as finely, up to the first even place, until
            // the pieces reach three reaches from the end, so twice the reach is measured along the curve
            // where a handle that does not reach out makes the curve start more slowly than its polygon.
            let mut covered = 0.0;
            let mut at = c.eval(side(0.0));
            for u in &fine {
                let q = c.eval(side(*u));
                covered += at.distance(q);
                at = q;
            }
            let (mut from, mut levels) = (t, 0);
            while covered < 3.0 * reach && from < first && levels < 60 {
                let to = (2.0 * from).min(first);
                let piece_len = polygon_len(if from_start { c.subsegment(from..to) } else { c.subsegment(1.0 - to..1.0 - from) });
                let m = pieces(piece_len);
                for j in 1..=m {
                    let u = from + (to - from) * j as f64 / m as f64;
                    let q = c.eval(side(u));
                    covered += at.distance(q);
                    at = q;
                    fine.push(u);
                }
                (from, levels) = (to, levels + 1);
            }
            places.extend(fine.into_iter().map(side));
        }
    }
    places.retain(|u| *u > 0.0 && *u <= 1.0);
    places.sort_by(f64::total_cmp);
    places.dedup();
    places
}

/// The degrees between the directions `u` and `v`, `None` when either has no length or is not a
/// number.
fn turn_between(u: kurbo::Vec2, v: kurbo::Vec2) -> Option<f64> {
    let (lu, lv) = (u.hypot(), v.hypot());
    if !(lu.is_finite() && lv.is_finite() && lu > 1e-12 && lv > 1e-12) {
        return None;
    }
    let deg = u.cross(v).atan2(u.dot(v)).abs().to_degrees();
    deg.is_finite().then_some(deg)
}

/// The degrees the path turns by at `a`, between the direction it arrives from `prev` along and the one
/// it leaves for `next` along, as [`turn_between`] gives them.
fn anchor_turn(prev: Anchor, a: Anchor, next: Anchor) -> Option<f64> {
    let arrive = [a.p - a.h_in, a.p - prev.h_out, a.p - prev.p].into_iter().find(|d| d.hypot() > 1e-12).unwrap_or_default();
    let leave = [a.h_out - a.p, next.h_in - a.p, next.p - a.p].into_iter().find(|d| d.hypot() > 1e-12).unwrap_or_default();
    turn_between(arrive, leave)
}

/// Which anchors of `anchors` (a closed path when `closed`) the Smooth tool keeps as corners: those
/// where the path turns by more than [`SMOOTH_CORNER_DEG`] at the anchor itself, between the
/// direction it arrives along and the one it leaves along, and also over `reach` and over twice
/// `reach` on either side of it, between the direction from the point that far back along the path
/// to the anchor and the direction from the anchor to the point that far ahead. The points are taken
/// no farther than the ends of an open path, and no more than an eighth of the way round a closed
/// one. A jag or a bump smaller than the reach turns sharply at its anchor but not over twice the
/// reach, and an anchor in the middle of a tight curve turns over the reach but not at the anchor, so
/// neither is kept. An open path's first and last anchors are never corners.
fn smooth_corners(anchors: &[Anchor], closed: bool, reach: f64) -> Vec<bool> {
    let n = anchors.len();
    let mut corners = vec![false; n];
    if n < 2 || (n < 3 && !closed) {
        return corners;
    }
    // The distances on either side the turn is measured over: one reach and two, no more than an
    // eighth of the way round a closed path. Over that much of a circle the path turns by 45°, so a
    // loop shorter than the reach is not all corners, while a square's or a triangle's corners still are.
    let mut spans = [reach, 2.0 * reach];
    // The lengths along the path ahead and back, measured once when an anchor needs them.
    let (mut ahead, mut back) = (None, None);
    if closed {
        let total = ahead.get_or_insert_with(|| walk_blocks(anchors, closed, true, reach)).first().map_or(0.0, |lens| lens.iter().take(n).sum());
        if !(total.is_finite() && total > 0.0) {
            return corners;
        }
        spans = spans.map(|r| r.min(total / 8.0));
    }
    for (i, flag) in corners.iter_mut().enumerate() {
        if !closed && (i == 0 || i == n - 1) {
            continue;
        }
        let (prev, a, next) = (anchors[(i + n - 1) % n], anchors[i], anchors[(i + 1) % n]);
        if !anchor_turn(prev, a, next).is_some_and(|t| t > SMOOTH_CORNER_DEG) {
            continue;
        }
        let back = back.get_or_insert_with(|| walk_blocks(anchors, closed, false, reach));
        let [Some(back_near), Some(back_far)] = spans.map(|r| point_along(anchors, closed, (i, false), r, back, reach)) else { continue };
        let ahead = ahead.get_or_insert_with(|| walk_blocks(anchors, closed, true, reach));
        let [Some(ahead_near), Some(ahead_far)] = spans.map(|r| point_along(anchors, closed, (i, true), r, ahead, reach)) else { continue };
        *flag = [(back_near, ahead_near, spans[0]), (back_far, ahead_far, spans[1])]
            .into_iter()
            .all(|(back, ahead, r)| r <= 0.0 || turn_between(a.p - back, ahead - a.p).is_some_and(|t| t > SMOOTH_CORNER_DEG));
    }
    corners
}

/// The lengths [`walk`] measures along the segments of `anchors`, in the order a walk ahead
/// (`forward`) or back passes them, twice round, starting at the first anchor ahead or the last
/// anchor back, and added up in blocks: element `l` holds the lengths of each run of 2^`l`
/// segments that starts at a multiple of 2^`l`. Each block adds up only its own segments, so a short
/// stretch keeps its length next to very long ones. The segment past an open path's end has no
/// length.
fn walk_blocks(anchors: &[Anchor], closed: bool, forward: bool, reach: f64) -> Vec<Vec<f64>> {
    let n = anchors.len();
    let lens: Vec<f64> =
        (0..n).map(|k| walk(anchors, closed, (if forward { k } else { n - 1 - k }, forward), [f64::INFINITY; 2], reach, 1).1).collect();
    let mut blocks = vec![(0..2 * n).map(|k| lens[k % n]).collect::<Vec<f64>>()];
    while let Some(last) = blocks.last().filter(|b| b.len() > 1) {
        let next = last.as_chunks::<2>().0.iter().map(|[a, b]| a + b).collect();
        blocks.push(next);
    }
    blocks
}

/// The point `dist` along the path `anchors` from anchor `from.0`, ahead when `from.1` and back
/// otherwise, as [`walk`] finds it: an open path's end for a distance beyond the end, and `None`
/// when a length is not a number or is too large to add. The walk skips whole blocks of `blocks`
/// ([`walk_blocks`] in the same direction) that end no more than `dist` along the path, so a path of
/// very many short segments is not walked one segment at a time from each anchor.
fn point_along(anchors: &[Anchor], closed: bool, from: (usize, bool), dist: f64, blocks: &[Vec<f64>], reach: f64) -> Option<Point> {
    let (n, (i, forward)) = (anchors.len(), from);
    let start = if forward { i } else { n - 1 - i };
    let end = start
        + if closed {
            n
        } else if forward {
            n - 1 - i
        } else {
            i
        };
    let (mut pos, mut gone) = (start, 0.0);
    // The largest block that starts at `pos`, stays within the walk and ends within `dist`, until
    // none does; a block whose length is not a number is never skipped.
    while let Some((size, len)) = blocks.iter().enumerate().rev().find_map(|(l, lens)| {
        let size = 1usize << l;
        let len = lens.get(pos >> l).copied()?;
        (pos % size == 0 && pos + size <= end && gone + len <= dist).then_some((size, len))
    }) {
        pos += size;
        gone += len;
    }
    let at = if forward { pos % n } else { n - 1 - pos % n };
    walk(anchors, closed, (at, forward), [(dist - gone).max(0.0); 2], reach, n).0[0]
}

/// A walk along the path `anchors` from anchor `from.0`, ahead when `from.1` and back otherwise,
/// past no more than `segments` segments, measured along the lines between each curved segment's
/// points at [`corner_places`]. It gives the points at the distances `to` (in order, the nearer
/// first), an open path's end for one beyond the end, and `None` for one it did not reach within
/// `segments` segments, and the length it walked. Both points are `None` when it meets a length that
/// is not a number or is too large to add, and the length is then infinite.
fn walk(anchors: &[Anchor], closed: bool, from: (usize, bool), to: [f64; 2], reach: f64, segments: usize) -> ([Option<Point>; 2], f64) {
    let (n, forward) = (anchors.len(), from.1);
    let Some(mut here) = anchors.get(from.0).map(|a| a.p) else { return ([None; 2], 0.0) };
    let (mut at, mut gone) = (from.0, 0.0);
    let mut found: [Option<Point>; 2] = [None; 2];
    let mut at_end = false;
    'segments: for _ in 0..segments {
        let next = match (forward, closed) {
            (true, _) if at + 1 < n => at + 1,
            (true, true) => 0,
            (false, _) if at > 0 => at - 1,
            (false, true) => n - 1,
            _ => {
                at_end = true;
                break;
            }
        };
        let (a, b) = (anchors[at], anchors[next]);
        let c = if forward { CubicBez::new(a.p, a.h_out, b.h_in, b.p) } else { CubicBez::new(a.p, a.h_in, b.h_out, b.p) };
        let places = if c.p1 == c.p0 && c.p2 == c.p3 { vec![1.0] } else { corner_places(c, reach) };
        for u in places {
            let q = if u >= 1.0 { c.p3 } else { c.eval(u) };
            let d = here.distance(q);
            if !(d.is_finite() && (gone + d).is_finite()) {
                return ([None; 2], f64::INFINITY);
            }
            for (slot, &dist) in found.iter_mut().zip(&to) {
                if slot.is_none() && gone + d >= dist {
                    let t = if d > 0.0 { ((dist - gone) / d).clamp(0.0, 1.0) } else { 1.0 };
                    *slot = Some(here.lerp(q, t));
                }
            }
            gone += d;
            here = q;
            if found.iter().all(Option::is_some) {
                break 'segments;
            }
        }
        at = next;
    }
    // An open path that ends after the last segment walked ends there too.
    if !closed && at == if forward { n - 1 } else { 0 } {
        at_end = true;
    }
    (found.map(|p| p.or(at_end.then_some(here))), gone)
}

/// Whether `a` and `b` are the same anchors, to within a rounding error.
fn same_anchors(a: &[Anchor], b: &[Anchor]) -> bool {
    let near = |p: Point, q: Point| p.distance(q) <= 1e-9;
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| near(x.p, y.p) && near(x.h_in, y.h_in) && near(x.h_out, y.h_out))
}

/// An anchor of a path under a Smooth drag, and whether the drag split it off a segment without
/// changing the outline there. A split that no refit used is taken out again ([`without_splits`]).
#[derive(Clone, Copy, Debug)]
struct Knot {
    anchor: Anchor,
    split: bool,
}

/// The candidate indices in ascending order, paired with their slots in `keys`.
fn sorted_keys(keys: &[Option<usize>]) -> Vec<(usize, usize)> {
    let mut sorted: Vec<_> = keys.iter().enumerate().filter_map(|(slot, key)| key.map(|i| (i, slot))).collect();
    sorted.sort_unstable();
    sorted
}

/// The least a refit must lessen how far a stretch turns (radians, with each turn at an anchor counted
/// twice, as [`roughness`] measures it) to count as straightening out a turn. VectorCraft's own value.
const LEAST_TURN: f64 = 0.05;

/// The least share of a stretch's bending ([`roughness`]) a refit within the Fidelity must take away to
/// count as smoothing a stretch that keeps its turns. VectorCraft's own value.
const LEAST_BEND: f64 = 0.01;

/// The degrees a path must turn by at an anchor for a refit wider than the Fidelity to round it
/// ([`Refit::tries`]). A path smoothed before has no such anchor, so drags repeated over one place do not
/// drift from it. VectorCraft's own value.
const WIDE_CORNER_DEG: f64 = 10.0;

/// Whether the path `anchors` (closed when `closed`) turns by more than [`WIDE_CORNER_DEG`] at an anchor
/// other than an open path's ends, with the segments on both sides of it longer than `radius`, the tool's
/// reach. Short segments, such as those of a noisy line, are left to the refit within the Fidelity.
fn has_wide_corner(anchors: &[Anchor], closed: bool, radius: f64) -> bool {
    let n = anchors.len();
    let inner = if closed { 0..n } else { 1..n.saturating_sub(1) };
    inner.into_iter().any(|i| {
        let (prev, a, next) = (anchors[(i + n - 1) % n], anchors[i], anchors[(i + 1) % n]);
        let long = |p: Anchor, q: Anchor| polygon_len(CubicBez::new(p.p, p.h_out, q.h_in, q.p)) > radius;
        long(prev, a) && long(a, next) && anchor_turn(prev, a, next).is_some_and(|t| t > WIDE_CORNER_DEG)
    })
}

/// How many times the tool's reach the radius of the tightest bend of a segment must be under for a drag
/// over the segment's middle alone to add anchors to smooth it ([`refit_part`]). VectorCraft's own value.
const TIGHT_BEND: f64 = 4.0;

/// Pieces [`bends_tightly`] looks at each segment at the ends of.
const TIGHT_PIECES: usize = 64;

/// Whether the open run `anchors` bends somewhere along a segment round a circle of radius less than
/// `radius`.
fn bends_tightly(anchors: &[Anchor], radius: f64) -> bool {
    anchors.windows(2).any(|w| {
        let c = CubicBez::new(w[0].p, w[0].h_out, w[1].h_in, w[1].p);
        (0..=TIGHT_PIECES).any(|k| c.curvature(k as f64 / TIGHT_PIECES as f64).abs() * radius > 1.0)
    })
}

/// The refit of `part`, a run of knots with no kept corner between its ends, `None` when it stays as it
/// was. `free` is as in [`refit_options`], and `radius` is the tool's reach.
///
/// A refit is used only when it and the splits at the part's ends have no more anchors than the part had
/// between its ends before the drag. A refit with more is used only where it turns or bends less and
/// either the part had one anchor there, a corner turning by more than [`WIDE_CORNER_DEG`], and the
/// refit is one curve, or the part is the middle of a segment the drag split at both ends that bends
/// tighter than [`TIGHT_BEND`] times the reach and the refit is no more than two curves (VectorCraft's
/// own rule). So a drag over several anchors leaves no more of
/// them than it found, one over a lone corner can still round it between two new anchors, one over the
/// middle of a segment can smooth a bump or a cusp there, and drags repeated over a curve already
/// smoothed add no anchors to it.
fn refit_part(part: &[Knot], refit: Refit, radius: f64, free: [bool; 2], keys: &mut [Option<usize>]) -> Option<Vec<Knot>> {
    let rough = |part: &[Anchor]| roughness(&SubPath::new(part.to_vec(), false), radius / 8.0);
    let before: Vec<Anchor> = part.iter().map(|k| k.anchor).collect();
    let between = part.get(1..part.len().saturating_sub(1)).unwrap_or(&[]).iter().filter(|k| !k.split).count();
    let at_ends = [part.first(), part.last()].into_iter().flatten().filter(|k| k.split).count();
    let wide = has_wide_corner(&before, false, radius);
    // The part's one anchor between its ends, when it has one and the path turns there by more than
    // [`WIDE_CORNER_DEG`].
    let corner = between == 1
        && (1..part.len().saturating_sub(1))
            .any(|i| !part[i].split && anchor_turn(before[i - 1], before[i], before[i + 1]).is_some_and(|t| t > WIDE_CORNER_DEG));
    let tight = between == 0 && bends_tightly(&before, TIGHT_BEND * radius);
    refit.tries().find_map(|(refit, wider)| {
        if wider && !wide {
            return None;
        }
        let mut mapped = keys.to_vec();
        let after = refit_run(&before, refit, free, &mut mapped);
        if same_anchors(&after, &before) {
            return None;
        }
        let fewer = after.len().saturating_sub(2) + at_ends <= between;
        let lone = (corner && after.len() == 2) || (between == 0 && at_ends == 2 && after.len() <= 3 && tight);
        if !(fewer || lone) {
            return None;
        }
        let smoother = || {
            let (Some((t0, b0)), Some((t1, b1))) = (rough(&before), rough(&after)) else { return false };
            t0 - t1 >= LEAST_TURN || !wider && t1 <= t0 + 1e-6 && b0 - b1 >= LEAST_BEND * b0
        };
        (fewer && !wider || smoother()).then(|| {
            keys.copy_from_slice(&mapped);
            after.into_iter().map(|anchor| Knot { anchor, split: false }).collect()
        })
    })
}

/// [`refit_part`] of each part of the open run `knots` between its anchors marked in `corners`, so each
/// corner keeps its place and the direction the path arrives and leaves along. `free` applies to the
/// run's first and last anchors only. `None` when no part changes. `radius` is the tool's reach.
fn refit_split(knots: &[Knot], corners: &[bool], refit: Refit, radius: f64, free: [bool; 2], keys: &mut [Option<usize>]) -> Option<Vec<Knot>> {
    let last = knots.len().saturating_sub(1);
    let mut cuts: Vec<usize> = (1..last).filter(|&i| corners.get(i).copied().unwrap_or(false)).collect();
    cuts.insert(0, 0);
    cuts.push(last);
    let mut out: Vec<Knot> = Vec::with_capacity(knots.len());
    let candidates = sorted_keys(keys);
    let mut mapped = vec![None; keys.len()];
    let mut changed = false;
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let part = &knots[a..=b];
        let start = candidates.partition_point(|&(i, _)| i < a);
        let end = candidates.partition_point(|&(i, _)| i <= b);
        let span = &candidates[start..end];
        let mut local: Vec<_> = span.iter().map(|&(i, _)| Some(i - a)).collect();
        let refitted = refit_part(part, refit, radius, [free[0] && a == 0, free[1] && b == last], &mut local);
        for (&(_, slot), local) in span.iter().zip(local) {
            if let Some(i) = local {
                mapped[slot] = Some(out.len().saturating_sub(usize::from(a > 0)) + i);
            }
        }
        changed |= refitted.is_some();
        let new = refitted.unwrap_or_else(|| part.to_vec());
        match out.pop() {
            // The corner ends one part and starts the next: it keeps its place, and takes the handle
            // in from the part before and the handle out from the part after.
            Some(end) => {
                let mut rest = new.into_iter();
                if let Some(start) = rest.next() {
                    out.push(Knot { anchor: Anchor::with_handles(knots[a].anchor.p, end.anchor.h_in, start.anchor.h_out), split: false });
                }
                out.extend(rest);
            }
            None => out.extend(new),
        }
    }
    if changed {
        keys.copy_from_slice(&mapped);
    }
    changed.then_some(out)
}

/// The anchors of the open run `knots` without the splits between its ends that no refit used: the
/// two segments at such a split become the segment they were split off.
fn without_splits(knots: &[Knot], keys: &mut [Option<usize>]) -> Vec<Anchor> {
    let mut out: Vec<(usize, Knot)> = Vec::with_capacity(knots.len());
    let mut removed = vec![];
    for (i, &knot) in knots.iter().enumerate() {
        let mut next = knot;
        while let [.., (_, before), (index, at)] = out.as_mut_slice()
            && at.split
            && let Some((h_out, h_in)) = joined_handles(before.anchor, at.anchor, next.anchor)
        {
            before.anchor.h_out = h_out;
            next.anchor.h_in = h_in;
            if !keys.is_empty() {
                removed.push(*index);
            }
            out.pop();
        }
        out.push((i, next));
    }
    removed.sort_unstable();
    for key in keys {
        *key = key.and_then(|i| removed.binary_search(&i).err().map(|before| i - before));
    }
    out.into_iter().map(|(_, k)| k.anchor).collect()
}

/// The handles out of `a` and into `b` of the one segment that the segments from `a` to `at` and from
/// `at` to `b` are the two parts of, `None` when they are not the parts of one segment.
fn joined_handles(a: Anchor, at: Anchor, b: Anchor) -> Option<(Point, Point)> {
    if a.h_out == a.p && at.h_in == at.p && at.h_out == at.p && b.h_in == b.p {
        return Some((a.p, b.p));
    }
    // At the join the left and right derivatives of order k have lengths in the ratio
    // t^k : (1 - t)^k. At a stationary point the first derivative cannot recover t.
    let delta_in = at.p - at.h_in;
    let delta_out = at.h_out - at.p;
    let second_in = delta_in - (at.h_in - a.h_out);
    let second_out = (b.h_in - at.h_out) - delta_out;
    let third_in = second_in - ((at.h_in - a.h_out) - (a.h_out - a.p));
    let third_out = ((b.p - b.h_in) - (b.h_in - at.h_out)) - second_out;
    [
        (delta_in.hypot(), delta_out.hypot()),
        (second_in.hypot().sqrt(), second_out.hypot().sqrt()),
        (third_in.hypot().cbrt(), third_out.hypot().cbrt()),
    ]
    .into_iter()
    .find_map(|(before, after)| {
        let t = before / (before + after);
        if !(t > 0.0 && t < 1.0) {
            return None;
        }
        let whole = CubicBez::new(a.p, a.p + (a.h_out - a.p) / t, b.p + (b.h_in - b.p) / (1.0 - t), b.p);
        let (first, second) = (whole.subsegment(0.0..t), whole.subsegment(t..1.0));
        let near = |p: Point, q: Point| p.distance(q) <= 1e-9 * polygon_len(whole).max(1.0);
        (near(first.p3, at.p) && near(first.p2, at.h_in) && near(second.p1, at.h_out)).then_some((whole.p1, whole.p2))
    })
}

/// The options the Smooth tool refits with for `refit`. The tool cuts the path at its
/// corners first ([`smooth_corners`]), so within a part the refit keeps a corner only where the path
/// turns back on itself. `free` says whether the start and the end of the stretch refitted are ends of
/// an open path, whose direction then follows the smoothed path within the reach rather than the first
/// or last segment.
fn refit_options(refit: Refit, free: [bool; 2]) -> SimplifyOptions {
    SimplifyOptions {
        tolerance: refit.tol,
        corner_angle_deg: 179.0,
        straight_lines: false,
        smooth: refit.sigma,
        smooth_moved_only: refit.close,
        free_start: free[0],
        free_end: free[1],
    }
}

/// Map local candidates through a single-subpath refit, reusing the coincident fallback while the source point stays the same.
fn refitted_keys(piece: &PathData, fitted: &po::SimplifiedPart, keys: &mut [Option<usize>]) {
    let mut cached: Option<(Point, Option<usize>)> = None;
    for key in keys {
        *key = key.and_then(|i| {
            if let Some(&(_, mapped)) = fitted.anchors.get(&(0, i)) {
                return Some(mapped);
            }
            let point = piece.subpaths.first()?.anchors.get(i)?.p;
            if let Some((source, mapped)) = cached
                && source == point
            {
                return mapped;
            }
            let mapped = po::refitted_key_anchor(piece, fitted, (0, i)).map(|(_, i)| i);
            cached = Some((point, mapped));
            mapped
        });
    }
}

fn fit_with_keys(piece: &PathData, options: &SimplifyOptions, keys: &mut [Option<usize>]) -> PathData {
    if keys.iter().any(Option::is_some) {
        let fitted = po::simplify_with_origin(piece, options);
        refitted_keys(piece, &fitted, keys);
        fitted.path
    } else {
        po::simplify_with(piece, options)
    }
}

/// Smooth and refit the anchors of an open run `a[lo..=hi]` keeping its end points and outer handles.
/// `free` says whether its first and last anchors are ends of an open path: the curve leaving or
/// arriving at such an end can turn.
fn refit_run(anchors: &[Anchor], refit: Refit, free: [bool; 2], keys: &mut [Option<usize>]) -> Vec<Anchor> {
    let piece = PathData::single(SubPath::new(anchors.to_vec(), false));
    let mut mapped = keys.to_vec();
    let fitted = fit_with_keys(&piece, &refit_options(refit, free), &mut mapped);
    let Some(mut out) = fitted.subpaths.into_iter().next().map(|s| s.anchors).filter(|a| a.len() >= 2) else { return anchors.to_vec() };
    keys.copy_from_slice(&mapped);
    let (f, l) = (anchors[0], anchors[anchors.len() - 1]);
    let last = out.len() - 1;
    out[0].p = f.p;
    out[0].h_in = f.h_in;
    out[last].p = l.p;
    out[last].h_out = l.h_out;
    for a in &mut out {
        *a = Anchor::with_handles(a.p, a.h_in, a.h_out);
    }
    out.into_vec()
}

/// Pieces of curve that one Smooth drag measures against the drag while it searches the segments
/// under it ([`reach_samples`]), besides the whole of each curved segment, which is measured once
/// however many there are: a drag measures no more than this many pieces plus one for each curved
/// segment of the paths it searches. Shared equally by the curved segments that come within its
/// reach, it is enough to search 300,000 pt of curve within the default reach of the drag.
const MAX_REACH_PIECES: usize = 1 << 17;

#[cfg(test)]
thread_local! {
    /// Tests: how many pieces of curve [`reach_samples`] measured against a drag on this thread.
    static PIECES_MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The box around the control points of `s`, which holds all of `s`.
fn control_box(s: CubicBez) -> Rect {
    Rect::from_points(s.p0, s.p1).union_pt(s.p2).union_pt(s.p3)
}

/// The stretches of the drag `pts` (stretch `k` runs from `pts[k]` to the next point; a drag of one
/// point has the point as its only stretch).
fn drag_stretches(pts: &[Point]) -> Vec<usize> {
    (0..pts.len().saturating_sub(1).max(1)).collect()
}

/// The stretches of the drag `pts` among `of` whose bounds come within `radius` of `r` on both
/// axes: every stretch within `radius` of a point in `r`, and perhaps a few more.
fn stretches_near(pts: &[Point], of: &[usize], r: Rect, radius: f64) -> Vec<usize> {
    #[cfg(test)]
    STRETCH_TESTS.with(|c| c.set(c.get() + of.len()));
    let r = r.inflate(radius, radius);
    of.iter()
        .copied()
        .filter(|&k| {
            let Some(&a) = pts.get(k) else { return false };
            let b = pts.get(k + 1).copied().unwrap_or(a);
            a.x.min(b.x) <= r.x1 && a.x.max(b.x) >= r.x0 && a.y.min(b.y) <= r.y1 && a.y.max(b.y) >= r.y0
        })
        .collect()
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times this thread measured a point or a box against one stretch of a drag.
    static STRETCH_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Most grid cells [`DragReach`] lists one stretch of the drag in. A stretch whose reach covers more
/// is measured against every point and box instead.
const MAX_STRETCH_CELLS: usize = 64;

/// Most grid cells across the drag's bounds on each axis in [`DragReach`].
const MAX_DRAG_CELLS: f64 = 1024.0;

/// The stretches of a Smooth drag listed by the cells of a grid that their reach covers, so that a
/// point or a piece of path is measured only against the stretches whose reach it is in. Each query
/// gives at least every stretch that measuring against the whole drag finds in reach, so the results
/// are the same as measuring against the whole drag.
struct DragReach<'a> {
    pts: &'a [Point],
    radius: f64,
    /// Every stretch of the drag, in order.
    all: Vec<usize>,
    /// The drag's bounds grown by more than `radius`, with the cell size; `None` when the drag or
    /// the reach is not a finite number, and then every query gives every stretch.
    grid: Option<(Rect, f64)>,
    cells: HashMap<(i64, i64), Vec<usize>>,
    /// The stretches whose reach covers more than [`MAX_STRETCH_CELLS`] cells.
    wide: Vec<usize>,
}

impl<'a> DragReach<'a> {
    fn new(pts: &'a [Point], radius: f64) -> Self {
        let all = drag_stretches(pts);
        let mut reach = DragReach { pts, radius, all, grid: None, cells: HashMap::new(), wide: vec![] };
        if pts.is_empty() || !radius.is_finite() || pts.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            return reach;
        }
        // Enough more than the reach to cover the rounding of each distance and box measured.
        let size = pts.iter().fold(0.0_f64, |m, p| m.max(p.x.abs()).max(p.y.abs()));
        let pad = radius + 1e-6 * radius.max(1.0) + 1e-9 * size;
        let area = poly_bounds(pts, pad);
        let cell = pad.max(area.width().max(area.height()) / MAX_DRAG_CELLS);
        if !(cell.is_finite() && cell > 0.0 && area.width().is_finite() && area.height().is_finite()) {
            return reach;
        }
        reach.grid = Some((area, cell));
        for &k in &reach.all {
            let Some(&a) = pts.get(k) else { continue };
            let b = pts.get(k + 1).copied().unwrap_or(a);
            let r = Rect::from_points(a, b).inflate(pad, pad);
            let ((x0, y0), (x1, y1)) = (reach.cell_of(Point::new(r.x0, r.y0)), reach.cell_of(Point::new(r.x1, r.y1)));
            if (x1 - x0 + 1).saturating_mul(y1 - y0 + 1) > MAX_STRETCH_CELLS as i64 {
                reach.wide.push(k);
                continue;
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    reach.cells.entry((x, y)).or_default().push(k);
                }
            }
        }
        reach
    }

    /// The cell `q` is in, counted from the corner of the grid.
    fn cell_of(&self, q: Point) -> (i64, i64) {
        let Some((area, cell)) = self.grid else { return (0, 0) };
        (((q.x - area.x0) / cell).floor() as i64, ((q.y - area.y0) / cell).floor() as i64)
    }

    /// Whether `q` is within the reach of the drag, and `slack` more.
    fn in_reach(&self, q: Point, slack: f64) -> bool {
        let limit = self.radius + slack;
        let Some((area, _)) = self.grid else { return dist_to_stretches(self.pts, &self.all, q) <= limit };
        if !(q.x >= area.x0 && q.x <= area.x1 && q.y >= area.y0 && q.y <= area.y1) {
            return false;
        }
        let listed = self.cells.get(&self.cell_of(q)).map_or(&[][..], Vec::as_slice);
        dist_to_stretches(self.pts, listed, q).min(dist_to_stretches(self.pts, &self.wide, q)) <= limit
    }

    /// The stretches, in order, that may come within the reach of `r`: at least every one that
    /// [`stretches_near`] gives for `r` from the whole drag.
    fn near_rect(&self, r: Rect) -> Vec<usize> {
        let Some((area, _)) = self.grid else { return self.all.clone() };
        let (x0, x1, y0, y1) = (r.x0.max(area.x0), r.x1.min(area.x1), r.y0.max(area.y0), r.y1.min(area.y1));
        if !(x0 <= x1 && y0 <= y1) {
            return vec![];
        }
        let ((cx0, cy0), (cx1, cy1)) = (self.cell_of(Point::new(x0, y0)), self.cell_of(Point::new(x1, y1)));
        if (cx1 - cx0 + 1).saturating_mul(cy1 - cy0 + 1) > self.all.len() as i64 {
            return self.all.clone();
        }
        let mut out = self.wide.clone();
        for x in cx0..=cx1 {
            for y in cy0..=cy1 {
                out.extend(self.cells.get(&(x, y)).into_iter().flatten());
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// The distance from `q` to the nearest of the stretches `of` of the drag `pts`.
fn dist_to_stretches(pts: &[Point], of: &[usize], q: Point) -> f64 {
    #[cfg(test)]
    STRETCH_TESTS.with(|c| c.set(c.get() + of.len()));
    of.iter()
        .filter_map(|&k| {
            let a = *pts.get(k)?;
            Some(dist_to_polyline(&[a, pts.get(k + 1).copied().unwrap_or(a)], q))
        })
        .fold(f64::INFINITY, f64::min)
}

/// The place on `s` (0 to 1) nearest to the stretches `of` of the drag `pts`, and its distance from
/// them. For each stretch the nearest place is at one of the stretch's ends, at an end of `s`, or
/// where `s` crosses the stretch's line or stops moving toward or away from it.
fn nearest_to_stretches(s: CubicBez, pts: &[Point], of: &[usize]) -> (f64, f64) {
    let (c1, c2, c3) = (3.0 * (s.p1 - s.p0), 3.0 * ((s.p2 - s.p1) - (s.p1 - s.p0)), (s.p3 - s.p0) - 3.0 * (s.p2 - s.p1));
    let mut best = (0.5, f64::INFINITY);
    for &k in of {
        let Some(&a) = pts.get(k) else { continue };
        let b = pts.get(k + 1).copied().unwrap_or(a);
        let mut places: Vec<f64> = vec![0.0, 1.0, s.nearest(a, 1e-9).t, s.nearest(b, 1e-9).t];
        let d = b - a;
        if d.hypot() > 1e-12 {
            let (f0, f1, f2, f3) = (d.cross(s.p0 - a), d.cross(c1), d.cross(c2), d.cross(c3));
            places.extend(kurbo::common::solve_cubic(f0, f1, f2, f3));
            places.extend(kurbo::common::solve_quadratic(f1, 2.0 * f2, 3.0 * f3));
        }
        for u in places.into_iter().filter(|u| (0.0..=1.0).contains(u)) {
            let dist = dist_to_polyline(&[a, b], s.eval(u));
            if dist < best.1 {
                best = (u, dist);
            }
        }
    }
    best
}

/// How many curved segments of `pd` may come within the reach of the drag.
fn segments_in_reach(pd: &PathData, reach: &DragReach) -> usize {
    pd.subpaths
        .iter()
        .map(|sp| {
            (0..sp.segment_count())
                .filter(|&i| {
                    if vectorcraft_tools::draw2::segment_is_straight(sp, i) {
                        return false;
                    }
                    let b = control_box(sp.segment(i));
                    !stretches_near(reach.pts, &reach.near_rect(b), b, reach.radius).is_empty()
                })
                .count()
        })
        .sum()
}

/// Samples along the part of `c` from `t0` to `t1`, in order: (t, whether the point there is within
/// `radius` of the stretches `of` of the drag `pts`). A piece no stretch comes near gives one sample
/// out of reach; the others are halved until their control polygon is no longer than half the
/// reach, or until fewer than the two halves are left in this segment's `budget` or in `shared`,
/// the pieces the whole drag may still measure past the first piece of each segment, and then give
/// one sample: in reach at the piece's middle or at its place nearest the drag when either is in
/// reach, otherwise out of reach at its middle. Both halves of a piece are taken from `budget` and
/// from `shared` before either is measured, so a search measures no more than one piece besides
/// what it takes from them. Each piece measures only the stretches near
/// the piece it was cut from, so a long drag along a long curve costs about one pass over the drag
/// per halving, plus the stretches near each piece.
fn reach_samples(
    c: CubicBez,
    (t0, t1): (f64, f64),
    (pts, of): (&[Point], &[usize]),
    radius: f64,
    (budget, shared): (&mut usize, &mut usize),
    out: &mut Vec<(f64, bool)>,
) {
    #[cfg(test)]
    PIECES_MEASURED.set(PIECES_MEASURED.get() + 1);
    let s = c.subsegment(t0..t1);
    let mid = 0.5 * (t0 + t1);
    let near = stretches_near(pts, of, control_box(s), radius);
    if near.is_empty() {
        out.push((mid, false));
        return;
    }
    let len = s.p0.distance(s.p1) + s.p1.distance(s.p2) + s.p2.distance(s.p3);
    if len <= (radius / 2.0).max(1e-3) || *budget < 2 || *shared < 2 || mid <= t0 || mid >= t1 {
        // The piece's middle, or the place on it nearest the drag when the middle is out of reach.
        let sample = if dist_to_stretches(pts, &near, c.eval(mid)) <= radius {
            (mid, true)
        } else {
            let (u, dist) = nearest_to_stretches(s, pts, &near);
            if dist <= radius { (t0 + u * (t1 - t0), true) } else { (mid, false) }
        };
        out.push(sample);
        return;
    }
    *budget -= 2;
    *shared -= 2;
    reach_samples(c, (t0, mid), (pts, &near), radius, (&mut *budget, &mut *shared), out);
    reach_samples(c, (mid, t1), (pts, &near), radius, (budget, shared), out);
}

/// `sp` cut where the reach of the drag crosses its curved segments, whether each anchor of the
/// result is in reach, and whether each one was added. An anchor in reach is added in the middle of each stretch of a
/// segment in reach that does not run on from one of the segment's anchors in reach, and an anchor
/// out of reach in the middle of each stretch out of reach between two stretches in reach, so that a
/// stretch in reach is smoothed even when the segment's anchors are not, and the stretches between
/// stay as they are. A segment is searched no more than half the reach apart where it comes within
/// the reach of the drag ([`reach_samples`]): each curved segment is measured whole, and then up
/// to `share` more pieces of it are measured while the drag's `shared` pieces last, so the segments
/// in reach share the search equally whatever order they come in, and a segment searched after
/// the pieces run out is still found where its middle or its place nearest the drag is in reach.
#[cfg(test)]
fn mark_reached(sp: &SubPath, reach: &DragReach, search: (usize, &mut usize)) -> (SubPath, Vec<bool>, Vec<bool>) {
    mark_reached_with_keys(sp, reach, search, &mut [])
}

fn mark_reached_with_keys(
    sp: &SubPath,
    reach: &DragReach,
    (share, shared): (usize, &mut usize),
    keys: &mut [Option<usize>],
) -> (SubPath, Vec<bool>, Vec<bool>) {
    let (pts, radius) = (reach.pts, reach.radius);
    let n = sp.anchors.len();
    let marked: Vec<bool> = sp.anchors.iter().map(|a| reach.in_reach(a.p, 0.0)).collect();
    let mut places = vec![];
    for i in 0..sp.segment_count() {
        if vectorcraft_tools::draw2::segment_is_straight(sp, i) {
            continue;
        }
        let c = sp.segment(i);
        let (mut samples, mut budget) = (vec![], share);
        let near = reach.near_rect(control_box(c.subsegment(0.0..1.0)));
        reach_samples(c, (0.0, 1.0), (pts, &near), radius, (&mut budget, &mut *shared), &mut samples);
        // Stretches of samples alike, in order: (in reach, first, last).
        let mut runs: Vec<(bool, usize, usize)> = vec![];
        for (k, s) in samples.iter().enumerate() {
            match runs.last_mut() {
                Some(r) if r.0 == s.1 => r.2 = k,
                _ => runs.push((s.1, k, k)),
            }
        }
        let last = samples.len().saturating_sub(1);
        let (start, end) = (marked[i], marked[(i + 1) % n]);
        for (j, &(reached, first, to)) in runs.iter().enumerate() {
            let mid = samples[(first + to) / 2].0;
            let joined = (first == 0 && start) || (to == last && end);
            if reached && !joined {
                places.push((i, mid));
            }
            // A gap with reach on both sides: the segment's anchor or a stretch on each side.
            let before = if j == 0 { start } else { runs[j - 1].0 };
            let after = runs.get(j + 1).map_or(end, |r| r.0);
            if !reached && before && after {
                places.push((i, mid));
            }
        }
    }
    // A place on one of the segment's ends would name that anchor rather than add one.
    places.retain(|(_, t)| (1e-5..=1.0 - 1e-5).contains(t));
    if places.is_empty() {
        return (sp.clone(), marked, vec![false; n]);
    }
    let (out, added) = if keys.iter().any(Option::is_some) {
        let (out, added, moved) = pt::insert_at_mapped(sp, &places);
        for key in keys {
            *key = key.and_then(|i| moved.get(i).copied());
        }
        (out, added)
    } else {
        pt::insert_at(sp, &places)
    };
    // The anchors already there keep their marks. A new anchor split off at a sample in reach can
    // land a rounding error farther away than the sample.
    let mut kept = marked.into_iter();
    let marked = out
        .anchors
        .iter()
        .enumerate()
        .map(|(j, a)| if added.contains(&j) { reach.in_reach(a.p, 1e-9 * radius.max(1.0)) } else { kept.next().unwrap_or(false) })
        .collect();
    let mut new = vec![false; out.anchors.len()];
    for j in added {
        if let Some(flag) = new.get_mut(j) {
            *flag = true;
        }
    }
    (out, marked, new)
}

/// `sp` with the anchors in the drag's reach smoothed and refitted, `None` when none are in reach.
/// A closed path whose first anchor is in reach starts at the point of the refitted path nearest
/// that anchor's place, or at its anchor nearest there when that point would add one ([`start_within`];
/// VectorCraft's own rule). `search` is each curved segment's share of the
/// drag's search and the pieces the drag has left ([`mark_reached`]).
#[cfg(test)]
fn smooth_subpath(sp: &SubPath, reach: &DragReach, search: (usize, &mut usize), refit: Refit) -> Option<SubPath> {
    smooth_subpath_with_keys(sp, reach, search, refit, &mut [])
}

fn smooth_subpath_with_key(sp: &SubPath, reach: &DragReach, search: (usize, &mut usize), refit: Refit, key: &mut Option<usize>) -> Option<SubPath> {
    let Some(i) = *key else { return smooth_subpath_with_keys(sp, reach, search, refit, &mut []) };
    let point = sp.anchors.get(i)?.p;
    let sources: Vec<_> = sp.anchors.iter().enumerate().filter_map(|(j, a)| (j == i || a.p == point).then_some(j)).collect();
    let mut keys: Vec<_> = sources.iter().copied().map(Some).collect();
    let out = smooth_subpath_with_keys(sp, reach, search, refit, &mut keys)?;
    let anchors = sources.into_iter().zip(keys).filter_map(|(old, new)| new.map(|new| ((0, old), (0, new)))).collect();
    let fitted = po::SimplifiedPart { path: PathData::single(out), segments: Default::default(), anchors };
    *key = po::refitted_key_anchor(&PathData::single(sp.clone()), &fitted, (0, i)).map(|(_, i)| i);
    // Map a removed key at the original start to the start restored by the refit.
    if key.is_none()
        && sp.closed
        && sp.anchors.first().is_some_and(|a| a.p == point)
        && fitted.path.subpaths.first().and_then(|s| s.anchors.first()).is_some_and(|a| a.p == point)
    {
        *key = Some(0);
    }
    fitted.path.subpaths.into_iter().next()
}

/// Smooth a subpath while carrying the key and its coincident source candidates through each index change.
fn smooth_subpath_with_keys(
    sp: &SubPath,
    reach: &DragReach,
    search: (usize, &mut usize),
    refit: Refit,
    keys: &mut [Option<usize>],
) -> Option<SubPath> {
    if sp.anchors.len() < 2 {
        return None;
    }
    let radius = reach.radius;
    let near = &|q: Point| reach.in_reach(q, 0.0);
    // A drag along a segment smooths it even when its anchors are out of reach.
    let before = sp.anchors.len();
    let (sp, marked, added) = mark_reached_with_keys(sp, reach, search, keys);
    let sp = &sp;
    if !marked.iter().any(|m| *m) {
        return None;
    }
    let knots: Vec<Knot> = sp.anchors.iter().zip(&added).map(|(&anchor, &split)| Knot { anchor, split }).collect();
    if sp.closed {
        let start = sp.anchors[0].p;
        // An anchor out of reach, one of the path's own where there is one.
        let outside = || marked.iter().zip(&added).position(|(m, a)| !m && !a).or_else(|| marked.iter().position(|m| !m));
        let Some(k) = outside() else {
            let corners = smooth_corners(&sp.anchors.contiguous(), true, radius);
            let Some(c) = corners.iter().position(|c| *c) else {
                // Everything is in range and nothing is a corner: smooth the whole closed path,
                // across its start too, unless that takes more anchors than the path had. A wider refit
                // is tried only where the path has a wide corner and must also straighten out a turn.
                let path = PathData::single(sp.clone());
                let turns = |sp: &SubPath| roughness(sp, radius / 8.0).map_or(f64::NAN, |r| r.0);
                let wide = has_wide_corner(&sp.anchors.contiguous(), true, radius);
                return refit.tries().filter(|(_, wider)| !wider || wide).find_map(|(refit, wider)| {
                    let mut mapped = keys.to_vec();
                    let fitted = fit_with_keys(&path, &refit_options(refit, [false; 2]), &mut mapped).subpaths.into_iter().next()?;
                    let fitted = start_within(fitted, start, sp, before, &mut mapped);
                    let changed = !same_anchors(&fitted.anchors.contiguous(), &sp.anchors.contiguous());
                    let used = changed && fitted.anchors.len() <= before && (!wider || turns(sp) - turns(&fitted) >= LEAST_TURN);
                    used.then(|| {
                        keys.copy_from_slice(&mapped);
                        fitted
                    })
                });
            };
            // Cut the path open at a corner, which then ends the last part as well as starting the first.
            let mut open = knots;
            open.rotate_left(c);
            rotate_keys(keys, open.len(), c);
            let mut cut = corners;
            cut.rotate_left(c);
            open.push(open[0]);
            cut.push(true);
            let refitted = refit_split(&open, &cut, refit, radius, [false; 2], keys)?;
            let mut res = without_splits(&refitted, keys);
            let l = res.pop()?;
            if let Some(r0) = res.first_mut() {
                *r0 = Anchor::with_handles(r0.p, l.h_in, r0.h_out);
            }
            // The path starts where it did when the refit keeps an anchor there, and otherwise at its
            // point nearest there ([`start_within`]).
            close_keys(keys, res.len());
            return Some(start_within(SubPath::new(res, true), start, sp, before, keys));
        };
        // Rotate so an untouched anchor comes first, duplicate it at the end and treat as open.
        let mut open = knots;
        open.rotate_left(k);
        rotate_keys(keys, open.len(), k);
        let mut m = marked.clone();
        m.rotate_left(k);
        open.push(open[0]);
        m.push(false);
        let mut res = smooth_open(&open, &m, near, refit, radius, (false, keys))?;
        let l = res.pop()?;
        if let Some(r0) = res.first_mut() {
            r0.h_in = l.h_in;
        }
        // The anchor the open run started and ended at is taken out again when the drag split it off a
        // segment and no refit changed the segment there ([`without_splits`]).
        close_keys(keys, res.len());
        let mut joined = false;
        if added[k]
            && res.len() >= 3
            && let Some((h_out, h_in)) = joined_handles(res[res.len() - 1], res[0], res[1])
        {
            let last = res.len() - 1;
            res[last].h_out = h_out;
            res[1].h_in = h_in;
            res.remove(0);
            for key in keys.iter_mut() {
                *key = key.and_then(|i| i.checked_sub(1));
            }
            joined = true;
        }
        // With k = 0 the first anchor is out of reach and still starts the result.
        let res = SubPath::new(res, true);
        return Some(if k == 0 && !joined { res } else { start_within(res, start, sp, before, keys) });
    }
    smooth_open(&knots, &marked, near, refit, radius, (true, keys)).map(|res| SubPath::new(res, false))
}

fn rotate_keys(keys: &mut [Option<usize>], count: usize, offset: usize) {
    for key in keys {
        *key = key.map(|i| (i + count - offset) % count);
    }
}

fn close_keys(keys: &mut [Option<usize>], count: usize) {
    for key in keys {
        // The duplicated open end names the first anchor after the loop closes.
        if *key == Some(count) {
            *key = Some(0);
        }
    }
}

/// Start the closed path at its point nearest `start`, or at its nearest existing anchor if
/// splitting there would exceed both its current anchor count and the original budget.
fn start_within(mut path: SubPath, start: Point, orig: &SubPath, budget: usize, keys: &mut [Option<usize>]) -> SubPath {
    let count = path.anchors.len();
    let mut mapped = keys.to_vec();
    let started = po::start_nearest_with_anchors(path.clone(), start, orig, &mut mapped);
    if started.anchors.len() <= count.max(budget) {
        keys.copy_from_slice(&mapped);
        return started;
    }
    let nearest = (0..count).min_by(|&i, &j| path.anchors[i].p.distance(start).total_cmp(&path.anchors[j].p.distance(start)));
    if let Some(i) = nearest {
        path.anchors.rotate_left(i);
        rotate_keys(keys, count, i);
    }
    path
}

/// How much of a segment that ends in the drag's reach is in reach ([`split_at_reach`]).
enum Reach {
    /// All of it, or all but a sliver.
    Whole,
    /// No more than a sliver at its end.
    End,
    /// The part outside the reach, then the part in reach.
    Split(CubicBez, CubicBez),
}

/// Share of the tool's reach that the part of a segment in reach must be longer than for
/// [`split_at_reach`] to split the segment. VectorCraft's own value.
const REACH_SLIVER: f64 = 1.0 / 64.0;

/// The segment `c`, which ends in the drag's reach (`near`, `radius` points) and starts outside it,
/// split where it enters the reach. No more than 2% of its parameter range outside the reach is a
/// sliver, and so is a part in reach no longer than [`REACH_SLIVER`] of the reach.
fn split_at_reach(c: CubicBez, near: &dyn Fn(Point) -> bool, radius: f64) -> Reach {
    const STEPS: u32 = 32;
    let step = 1.0 / f64::from(STEPS);
    // Back from the end in reach to the first sample outside, then halving to the crossing.
    let Some(outside) = (1..=STEPS).map(|i| 1.0 - f64::from(i) * step).find(|t| !near(c.eval(*t))) else { return Reach::Whole };
    let (mut lo, mut hi) = (outside, outside + step);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if near(c.eval(mid)) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    // A straight segment's parts stay straight, their handles on their ends.
    let straight = c.p1 == c.p0 && c.p2 == c.p3;
    let part = |range| {
        let s = c.subsegment(range);
        if straight { CubicBez::new(s.p0, s.p0, s.p3, s.p3) } else { s }
    };
    if hi <= 0.02 {
        return Reach::Whole;
    }
    let (far, reach) = (part(0.0..hi), part(hi..1.0));
    if polygon_len(reach) <= REACH_SLIVER * radius { Reach::End } else { Reach::Split(far, reach) }
}

/// The anchors of `knots` with each run of `marked` ones smoothed and refitted as `refit` says,
/// together with the stretch of the segments leading into the run that is in the
/// drag's reach (`near`): a short drag smooths what is under it, and the rest of a long segment next
/// to it stays as it was (#1512). With `open`, `knots` are an open path, and the curve at its first
/// or last anchor turns with the smoothing when a run's refit reaches that anchor; a run's other ends,
/// and those of the open run a closed path is cut into, keep their direction. Each run keeps its
/// corners ([`smooth_corners`] within `radius`, the tool's reach, measured within the run), and a run
/// whose refit changes nothing stays as it was. `None` when no run changes.
fn smooth_open(
    knots: &[Knot],
    marked: &[bool],
    near: &dyn Fn(Point) -> bool,
    refit: Refit,
    radius: f64,
    (open, keys): (bool, &mut [Option<usize>]),
) -> Option<Vec<Anchor>> {
    let n = knots.len();
    let mut changed = false;
    let mut runs = vec![];
    let mut i = 0;
    while i < n {
        if marked[i] {
            let a = i;
            while i + 1 < n && marked[i + 1] {
                i += 1;
            }
            runs.push((a, i));
        }
        i += 1;
    }
    let mut out = EditsFromEnd::new(knots.to_vec());
    let mut candidates = sorted_keys(keys);
    let mut finished = Vec::with_capacity(candidates.len());
    let mut len = n;
    for (a, b) in runs.into_iter().rev() {
        let (mut lo, mut hi) = (a.saturating_sub(1), (b + 1).min(n - 1));
        // How much of the segments leading out of the run is in reach. A segment that is in reach
        // only at the run's anchor stays out of the piece, so the piece ends at that anchor rather
        // than in a sliver of a segment, which would leave the refit no direction to end along.
        let Some(span) = out.get(lo, hi) else { continue };
        let [first, start, end, last] = [0, a - lo, b - lo, hi - lo].map(|i| span[i].anchor);
        let after = if hi > b { split_at_reach(CubicBez::new(last.p, last.h_in, end.h_out, end.p), near, radius) } else { Reach::Whole };
        let before = if lo < a { split_at_reach(CubicBez::new(first.p, first.h_out, start.h_in, start.p), near, radius) } else { Reach::Whole };
        if matches!(after, Reach::End) {
            hi = b;
        }
        if matches!(before, Reach::End) {
            lo = a;
        }
        if hi == lo {
            continue;
        }
        let Some(piece) = out.get(lo, hi) else { continue };
        let mut piece = piece.to_vec();
        // The anchors outside the reach, kept with the part of their segment that is outside.
        let (mut head, mut tail) = (None, None);
        if let Reach::Split(far, reach) = after
            && let [.., inner, outer] = piece.as_mut_slice()
        {
            inner.anchor.h_out = reach.p2;
            tail = Some(Knot { anchor: Anchor { h_in: far.p1, ..outer.anchor }, split: outer.split });
            *outer = Knot { anchor: Anchor::with_handles(far.p3, reach.p1, far.p2), split: true };
        }
        if let Reach::Split(far, reach) = before
            && let [outer, inner, ..] = piece.as_mut_slice()
        {
            inner.anchor.h_in = reach.p2;
            head = Some(Knot { anchor: Anchor { h_out: far.p1, ..outer.anchor }, split: outer.split });
            *outer = Knot { anchor: Anchor::with_handles(far.p3, far.p2, reach.p1), split: true };
        }
        let free = [open && lo == 0 && head.is_none(), open && hi == n - 1 && tail.is_none()];
        let anchors: Vec<Anchor> = piece.iter().map(|k| k.anchor).collect();
        let corners = smooth_corners(&anchors, false, radius);
        let start = candidates.partition_point(|&(i, _)| i < lo);
        let end = candidates.partition_point(|&(i, _)| i <= hi);
        // A retained head is added only to the output. The input piece still has its split
        // boundary at slot zero, so original interior indices are relative to lo.
        let mut local: Vec<_> =
            candidates[start..end].iter().map(|&(i, _)| (!(i == lo && head.is_some() || i == hi && tail.is_some())).then_some(i - lo)).collect();
        let Some(new) = refit_split(&piece, &corners, refit, radius, free, &mut local) else { continue };
        changed = true;
        let count = new.len() + usize::from(head.is_some()) + usize::from(tail.is_some());
        // Candidates past the run keep their distance from the end through all remaining edits.
        finished.extend(candidates.drain(end..).map(|(i, slot)| (slot, len - i)));
        len = len - (hi - lo + 1) + count;
        let span = candidates.split_off(start);
        for ((i, slot), local) in span.into_iter().zip(local) {
            let retained = (i == lo && head.is_some(), i == hi && tail.is_some());
            if let Some(i) = replaced_key(Some(i), (lo, hi), count, retained, local.map(|i| usize::from(head.is_some()) + i)) {
                if i == lo {
                    // The preceding run can also replace the shared boundary anchor.
                    candidates.push((i, slot));
                } else {
                    finished.push((slot, len - i));
                }
            }
        }
        out.replace(lo, hi, head.into_iter().chain(new).chain(tail));
    }
    keys.fill(None);
    for (i, slot) in candidates {
        keys[slot] = Some(i);
    }
    for (slot, from_end) in finished {
        keys[slot] = Some(len - from_end);
    }
    changed.then(|| without_splits(&out.finish(), keys))
}

/// Map a key through one run replacement, keeping anchors outside the run and its retained ends.
fn replaced_key(key: Option<usize>, (lo, hi): (usize, usize), count: usize, (head, tail): (bool, bool), local: Option<usize>) -> Option<usize> {
    let i = key?;
    if i < lo {
        Some(i)
    } else if i > hi {
        Some(i - (hi - lo + 1) + count)
    } else if head {
        Some(lo)
    } else if tail {
        Some(lo + count - 1)
    } else {
        local.map(|i| lo + i)
    }
}

/// A list edited by replacing stretches of it, each one ending no later than where the one before
/// started, in time proportional to the items replaced and moved rather than to the list's length
/// for each edit.
struct EditsFromEnd<T> {
    /// The start of the list.
    head: Vec<T>,
    /// The rest of the list, last item first.
    rest: Vec<T>,
}

impl<T> EditsFromEnd<T> {
    fn new(items: Vec<T>) -> Self {
        EditsFromEnd { head: items, rest: vec![] }
    }

    /// The items `lo` to `hi` of the list, `None` when it is shorter.
    fn get(&mut self, lo: usize, hi: usize) -> Option<&[T]> {
        while self.head.len() <= hi {
            self.head.push(self.rest.pop()?);
        }
        self.head.get(lo..=hi)
    }

    /// The list with the items `lo` to `hi` replaced by `with`, as [`Vec::splice`] gives it. Leaves
    /// the list as it is when it is shorter.
    fn replace(&mut self, lo: usize, hi: usize, with: impl IntoIterator<Item = T>) {
        if lo > hi || self.get(lo, hi).is_none() {
            return;
        }
        self.rest.extend(self.head.drain(hi + 1..).rev());
        self.head.truncate(lo);
        self.head.extend(with);
    }

    fn finish(mut self) -> Vec<T> {
        self.head.extend(self.rest.into_iter().rev());
        self.head
    }
}

/// Most pieces [`roughness`] cuts one curved segment into.
const ROUGHNESS_SEGMENT_PIECES: usize = 1024;

/// Most pieces [`roughness`] cuts the curved segments of one subpath into, shared equally by them.
const ROUGHNESS_PIECES: usize = 1 << 18;

/// How rough the subpath `sp` is, measured along the lines between points on each curved segment
/// about `step` apart along its control polygon (at least 4 and at most
/// [`ROUGHNESS_SEGMENT_PIECES`] pieces a segment, fewer on a subpath of very many segments): how
/// much it turns along its length in radians, from the direction each segment leaves its first anchor
/// along to the one it arrives at its last anchor along, with each turn at an anchor counted twice;
/// and how much it bends, the sum of each turn between two pieces squared over their mean length.
/// `None` when a point or a turn is not a number.
fn roughness(sp: &SubPath, step: f64) -> Option<(f64, f64)> {
    let segments = sp.segment_count();
    let most = (ROUGHNESS_PIECES / segments.max(1)).clamp(4, ROUGHNESS_SEGMENT_PIECES);
    // The directions along the path, each with whether it leaves an anchor, and the pieces' vectors.
    let (mut dirs, mut pieces): (Vec<(kurbo::Vec2, bool)>, Vec<kurbo::Vec2>) = (vec![], vec![]);
    for i in 0..segments {
        let c = sp.segment(i);
        if sp.segment_is_line(i) {
            dirs.push((c.p3 - c.p0, true));
            pieces.push(c.p3 - c.p0);
            continue;
        }
        let leave = [c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0].into_iter().find(|d| d.hypot() > 1e-12).unwrap_or_default();
        let arrive = [c.p3 - c.p2, c.p3 - c.p1, c.p3 - c.p0].into_iter().find(|d| d.hypot() > 1e-12).unwrap_or_default();
        let len = polygon_len(c);
        let k = if step > 0.0 && step.is_finite() && len.is_finite() { (len / step).ceil().clamp(4.0, most as f64) as usize } else { most };
        dirs.push((leave, true));
        let mut at = c.p0;
        for j in 1..=k {
            let q = if j == k { c.p3 } else { c.eval(j as f64 / k as f64) };
            dirs.push((q - at, false));
            pieces.push(q - at);
            at = q;
        }
        dirs.push((arrive, false));
    }
    // A direction of no length is left out; the turn at an anchor is then taken at the next one.
    let mut kept: Vec<(kurbo::Vec2, bool)> = Vec::with_capacity(dirs.len());
    let mut at_anchor = false;
    for (d, anchor) in dirs {
        at_anchor |= anchor;
        if d.hypot() > 1e-12 {
            kept.push((d, at_anchor));
            at_anchor = false;
        }
    }
    pieces.retain(|d| d.hypot() > 1e-12);
    let turn = |u: kurbo::Vec2, v: kurbo::Vec2| u.cross(v).atan2(u.dot(v)).abs();
    let pairs = |n: usize| if sp.closed { n } else { n.saturating_sub(1) };
    let mut turning = 0.0;
    for j in 0..pairs(kept.len()) {
        let (u, (v, anchor)) = (kept[j].0, kept[(j + 1) % kept.len()]);
        turning += if anchor { 2.0 } else { 1.0 } * turn(u, v);
    }
    let mut bending = 0.0;
    for j in 0..pairs(pieces.len()) {
        let (u, v) = (pieces[j], pieces[(j + 1) % pieces.len()]);
        bending += turn(u, v).powi(2) / (0.5 * (u.hypot() + v.hypot()));
    }
    (turning.is_finite() && bending.is_finite()).then_some((turning, bending))
}

/// Whether the Smooth tool keeps `new`, the subpath `old` smoothed with the reach `radius`
/// (VectorCraft's own rule). Both are measured with [`roughness`] at one spacing, an eighth of the
/// reach or 1/512 of the diagonal of `old`'s control points, whichever is smaller. `new` must turn
/// no more than a thousandth more than `old` (counting a turn of less than 1 radian as 1), and it
/// must have fewer anchors, turn less, or bend more than a ten-thousandth less. A result that would
/// leave the path rougher, or that adds anchors or changes the path without smoothing it, is not
/// kept.
fn smoother(old: &SubPath, new: &SubPath, radius: f64) -> bool {
    let size = old.anchors.iter().fold(None, |r: Option<Rect>, a| {
        let b = Rect::from_points(a.p, a.h_in).union_pt(a.h_out);
        Some(r.map_or(b, |r| r.union(b)))
    });
    let step = (radius / 8.0).min(size.map_or(0.0, |r| r.width().hypot(r.height()) / 512.0));
    let (Some((t0, b0)), Some((t1, b1))) = (roughness(old, step), roughness(new, step)) else { return false };
    let scale = t0.max(1.0);
    t1 <= t0 + 1e-3 * scale && (new.anchors.len() < old.anchors.len() || t0 - t1 >= 1e-6 * scale || b0 - b1 > 1e-4 * b0)
}

pub(super) fn smooth_region(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.smoothRegion";
    let pts = points_param(p, "points", C)?;
    let radius = ranged(p, "radius", 12.0, vectorcraft_tools::draw2::REACH_RANGE, C)?;
    let tol = number_or(p, "fidelity", 2.5, C)?;
    let (lo, hi) = (vectorcraft_tools::draw2::SMOOTH_MIN_TOLERANCE, vectorcraft_tools::draw2::SMOOTH_MAX_TOLERANCE);
    if !(lo..=hi).contains(&tol) {
        return Err(bad(C, format!("`fidelity` must be from {lo} to {hi} pt")));
    }
    let smoothness = number_or(p, "smoothness", SMOOTH_SMOOTHNESS, C)?;
    if !(0.0..=100.0).contains(&smoothness) {
        return Err(bad(C, "`smoothness` must be from 0 to 100"));
    }
    let refit = Refit::new(radius, tol, smoothness);
    let st = s.doc()?;
    let mut plan = vec![];
    let (mut before, mut after) = (0, 0);
    let mut paths = vec![];
    for id in target_paths(st, &st.selection, poly_bounds(&pts, radius)) {
        paths.push((id, path_of(&st.doc, id)?.0));
    }
    let reach = DragReach::new(&pts, radius);
    // Each curved segment in reach gets the same share of the search, whatever order they come in,
    // and all of them together measure no more than `MAX_REACH_PIECES` pieces past their first.
    let in_reach: usize = paths.iter().map(|(_, pd)| segments_in_reach(pd, &reach)).sum();
    let share = (MAX_REACH_PIECES / in_reach.max(1)).max(1);
    let mut shared = MAX_REACH_PIECES;
    for (id, pd) in paths {
        let mut changed = false;
        let mut key = st.selection.key_anchor.filter(|(k, _)| *k == id).map(|(_, r)| r);
        let subs: Vec<SubPath> = pd
            .subpaths
            .iter()
            .enumerate()
            .map(|(si, sp)| {
                let old_key = key.filter(|&(sub, _)| sub == si).map(|(_, i)| i);
                let mut mapped = old_key;
                match smooth_subpath_with_key(sp, &reach, (share, &mut shared), refit, &mut mapped) {
                    Some(n) if n != *sp && n.anchors.len() >= 2 && smoother(sp, &n, radius) => {
                        changed = true;
                        if old_key.is_some() {
                            key = mapped.map(|i| (si, i));
                        }
                        n
                    }
                    _ => sp.clone(),
                }
            })
            .collect();
        if changed && subs != pd.subpaths {
            let np = PathData::new(subs);
            before += pd.anchor_count();
            after += np.anchor_count();
            plan.push((id, np, key));
        }
    }
    if plan.is_empty() {
        return Ok(json!({ "ids": [], "before": 0, "after": 0 }));
    }
    let ids: Vec<NodeId> = plan.iter().map(|(id, _, _)| *id).collect();
    s.edit("Smooth", |d, sel| {
        for (id, np, key) in plan {
            *path_mut(d, id)? = np;
            // The smoothed path has new anchors, so the old anchor and segment indices are
            // dropped and the path stays selected whole.
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
            sel.renumber_key_anchor(id, |_| key);
        }
        Ok(())
    })?;
    let mut v = ids_json(&ids);
    v["before"] = json!(before);
    v["after"] = json!(after);
    Ok(v)
}

// ---------- Join tool ----------

/// Most open subpaths the Join tool compares pairwise for crossings before it only joins ends.
const MAX_TRIM_SUBPATHS: usize = 64;

/// One end of an open subpath that runs on past where it crosses another: the part kept, which
/// ends at the crossing, and the part past it.
struct Overhang {
    kept: SubPath,
    cut: SubPath,
}

impl Overhang {
    fn at(&self) -> Option<Point> {
        self.kept.anchors.last().map(|a| a.p)
    }
}

/// The overhangs of `sp` at its first and last crossing (`places`: subpath, segment, t, in order).
/// A crossing on an end anchor leaves no overhang there.
fn overhangs(sp: &SubPath, places: &[(usize, usize, f64)]) -> Vec<Overhang> {
    let mut out = vec![];
    for (place, at_start) in [(places.first(), true), (places.last(), false)] {
        let Some(&(_, seg, t)) = place else { continue };
        let (split, marks) = pt::insert_at(sp, &[(seg, t)]);
        let Ok([first, second]) = <[SubPath; 2]>::try_from(split.cut_at(&marks)) else { continue };
        let (mut kept, cut) = if at_start { (second, first) } else { (first, second) };
        if at_start {
            kept.reverse();
        }
        out.push(Overhang { kept, cut });
    }
    out
}

/// Does the scrub `pts` (`scrub` as a path) cross `cut` or pass within `tol` of it?
fn scrubbed(cut: &SubPath, pts: &[Point], scrub: &PathData, tol: f64) -> bool {
    let pd = PathData::single(cut.clone());
    pt::crossings(&[&pd, scrub], false).is_some_and(|c| c.first().is_some_and(|v| !v.is_empty()))
        || cut.anchors.iter().any(|a| dist_to_polyline(pts, a.p) <= tol)
        || pts.iter().any(|q| pd.nearest(*q).is_some_and(|n| n.4 <= tol))
}

/// Two crossing open subpaths, each `(path, subpath)`, trimmed and joined at the crossing.
struct TrimJoin {
    a: (NodeId, usize),
    b: (NodeId, usize),
    joined: SubPath,
}

/// #5844: two open subpaths among `ids` that cross, where the scrub runs over the part of each
/// that overhangs the crossing, trimmed at the crossing and joined there with a corner. When
/// several pairs or ends qualify, the one trimming the least wins.
fn trim_join(d: &vectorcraft_doc::Document, ids: &[NodeId], pts: &[Point], tol: f64) -> Result<Option<TrimJoin>> {
    let mut open = vec![];
    for &id in ids {
        let (pd, _) = path_of(d, id)?;
        open.extend(pd.subpaths.into_iter().enumerate().filter(|(_, sp)| !sp.closed && sp.anchors.len() >= 2).map(|(si, sp)| (id, si, sp)));
    }
    if open.len() > MAX_TRIM_SUBPATHS {
        return Ok(None);
    }
    let scrub = PathData::single(SubPath::polyline(pts, false));
    let mut best: Option<(f64, TrimJoin)> = None;
    for (i, (ida, sa, a)) in open.iter().enumerate() {
        for (idb, sb, b) in open.iter().skip(i + 1) {
            let (pa, pb) = (PathData::single(a.clone()), PathData::single(b.clone()));
            let Some(places) = pt::crossings(&[&pa, &pb], false) else { continue };
            let (Some(on_a), Some(on_b)) = (places.first(), places.get(1)) else { continue };
            let (oa, ob) = (overhangs(a, on_a), overhangs(b, on_b));
            for x in oa.iter().filter(|o| scrubbed(&o.cut, pts, &scrub, tol)) {
                for y in ob.iter().filter(|o| scrubbed(&o.cut, pts, &scrub, tol)) {
                    let (Some(xa), Some(ya)) = (x.at(), y.at()) else { continue };
                    let trimmed = subpath_len(&x.cut) + subpath_len(&y.cut);
                    if xa.distance(ya) > 1e-2 || best.as_ref().is_some_and(|b| b.0 <= trimmed) {
                        continue;
                    }
                    // `x` ends at the crossing; `y`, reversed, starts there: one corner anchor.
                    let mut joined = x.kept.clone();
                    let mut rest = y.kept.clone();
                    rest.reverse();
                    let (Some(last), Some(first)) = (joined.anchors.last_mut(), rest.anchors.first()) else { continue };
                    *last = Anchor { p: last.p, h_in: last.h_in, h_out: first.h_out + (last.p - first.p), kind: craft_geom::AnchorKind::Corner };
                    joined.anchors.extend(rest.anchors.into_iter().skip(1));
                    best = Some((trimmed, TrimJoin { a: (*ida, *sa), b: (*idb, *sb), joined }));
                }
            }
        }
    }
    Ok(best.map(|(_, t)| t))
}

pub(super) fn join_scrub(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.joinScrub";
    let pts = points_param(p, "points", C)?;
    let tol = ranged(p, "tolerance", 12.0, vectorcraft_tools::draw2::REACH_RANGE, C)?;
    let st = s.doc()?;
    let targets = target_paths(st, &st.selection, poly_bounds(&pts, tol));
    // Paths that cross with their ends scrubbed are trimmed there and joined (#5844).
    if let Some(TrimJoin { a: (ida, sa), b: (idb, sb), joined }) = trim_join(&st.doc, &targets, &pts, tol)? {
        s.edit("Join", |d, sel| {
            let missing = || crate::EngineError::Other("Join: a subpath went missing".into());
            *path_mut(d, ida)?.subpaths.get_mut(sa).ok_or_else(missing)? = joined;
            let pbm = path_mut(d, idb)?;
            if sb >= pbm.subpaths.len() {
                return Err(missing());
            }
            pbm.subpaths.remove(sb);
            if ida != idb && pbm.is_empty() {
                d.remove(idb)?;
            }
            sel.set([ida]);
            Ok(())
        })?;
        return Ok(json!({ "id": ida.0 }));
    }
    // Open endpoints near the scrub, ordered along it: (order, id, subpath, at_start).
    let poly = {
        let mut bp = BezPath::new();
        bp.move_to(pts[0]);
        for q in &pts[1..] {
            bp.line_to(*q);
        }
        bp
    };
    let order = |q: Point| -> f64 {
        poly.segments()
            .enumerate()
            .map(|(i, sg)| (i as f64 + sg.nearest(q, 1e-6).t, sg.nearest(q, 1e-6).distance_sq))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0.0, |x| x.0)
    };
    let (first_pt, last_pt) = (pts.first().copied(), pts.last().copied());
    let mut ends: Vec<(f64, NodeId, usize, bool, Point)> = vec![];
    for id in targets {
        let (pd, _) = path_of(&st.doc, id)?;
        for (si, sp) in pd.subpaths.iter().enumerate() {
            if sp.closed || sp.anchors.len() < 2 {
                continue;
            }
            for (start, a) in [(true, sp.anchors[0].p), (false, sp.anchors[sp.anchors.len() - 1].p)] {
                let on_scrub = dist_to_polyline(&pts, a) <= tol;
                let near_start = first_pt.is_some_and(|p| a.distance(p) <= tol);
                let near_end = last_pt.is_some_and(|p| a.distance(p) <= tol);
                if !on_scrub && !near_start && !near_end {
                    continue;
                }
                let ord = if on_scrub {
                    order(a)
                } else if near_start && (!near_end || first_pt.is_some_and(|p| a.distance(p) <= a.distance(last_pt.unwrap_or(p)))) {
                    -1.0
                } else {
                    1e30
                };
                ends.push((ord, id, si, start, a));
            }
        }
    }
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    if ends.len() < 2 {
        return Ok(json!({ "id": null }));
    }
    let (_, ida, sa, starta, pa) = ends[0];
    let (_, idb, sb, startb, pb) = ends[1];
    let mid = pa.midpoint(pb);
    let merge = pa.distance(pb) <= tol;
    s.edit("Join", |d, sel| {
        if ida == idb && sa == sb {
            let path = path_mut(d, ida)?;
            let sp = &mut path.subpaths[sa];
            if merge
                && sp.anchors.len() > 2
                && let Some(l) = sp.anchors.pop()
            {
                let d0 = mid - sp.anchors[0].p;
                sp.anchors[0].translate(d0);
                sp.anchors[0].h_in = l.h_in + (mid - l.p);
            }
            sp.closed = true;
            sel.set([ida]);
            return Ok(());
        }
        let (pdb, _) = path_of(d, idb)?;
        let mut x = path_of(d, ida)?.0.subpaths[sa].clone();
        let mut y = pdb.subpaths[sb].clone();
        if starta {
            x.reverse();
        }
        if !startb {
            y.reverse();
        }
        if merge
            && !y.anchors.is_empty()
            && let Some(last) = x.anchors.last_mut()
        {
            let yf = y.anchors.remove(0);
            let lp = last.p;
            last.translate(mid - lp);
            last.h_out = yf.h_out + (mid - yf.p);
            *last = Anchor::with_handles(last.p, last.h_in, last.h_out);
        }
        x.anchors.extend(y.anchors);
        if ida == idb {
            let path = path_mut(d, ida)?;
            path.subpaths[sa] = x;
            path.subpaths.remove(sb);
        } else {
            path_mut(d, ida)?.subpaths[sa] = x;
            let pbm = path_mut(d, idb)?;
            pbm.subpaths.remove(sb);
            if pbm.is_empty() {
                d.remove(idb)?;
            }
        }
        sel.set([ida]);
        Ok(())
    })?;
    Ok(json!({ "id": ida.0 }))
}

#[cfg(test)]
mod tests {
    use craft_pathops::START_SNAP;

    use super::*;

    /// A closed ring of four smooth anchors round (100, 100) with radius 50.
    fn ring() -> SubPath {
        let k = 0.5523 * 50.0;
        let a = |x: f64, y: f64, dx: f64, dy: f64| Anchor::with_handles(Point::new(x, y), Point::new(x - dx, y - dy), Point::new(x + dx, y + dy));
        SubPath::new(vec![a(150.0, 100.0, 0.0, k), a(100.0, 150.0, -k, 0.0), a(50.0, 100.0, 0.0, -k), a(100.0, 50.0, k, 0.0)], true)
    }

    #[test]
    fn a_closed_refit_with_no_anchor_to_spare_rotates_to_a_surviving_start() {
        let original = ring();
        let start = original.segment(1).eval(0.7);
        let mut keys = [Some(0), Some(2)];
        let out = start_within(original.clone(), start, &original, original.anchors.len(), &mut keys);
        assert_eq!(out.anchors.len(), original.anchors.len());
        assert_eq!(out.anchors[0].p, original.anchors[2].p);
        for (index, mapped) in [0, 2].into_iter().zip(keys) {
            assert_eq!(out.anchors[mapped.unwrap()].p, original.anchors[index].p);
        }
    }

    #[test]
    fn removing_unused_stationary_splits_recovers_the_source_curve_and_key_indices() {
        // Both cubics have a stationary midpoint. Only the second also has zero second derivative.
        for controls in [[(3.0, 0.0), (-1.0, 2.0), (-1.0, -4.0), (3.0, 6.0)], [(0.0, 0.0), (4.0, 0.0), (0.0, 0.0), (4.0, 0.0)]] {
            let [a, b, c, d] = controls.map(Point::from);
            let curve = CubicBez::new(a, b, c, d);
            let (l, r) = (curve.subsegment(0.0..0.5), curve.subsegment(0.5..1.0));
            let knots = [
                Knot { anchor: Anchor::with_handles(l.p0, l.p0, l.p1), split: false },
                Knot { anchor: Anchor::with_handles(l.p3, l.p2, r.p1), split: true },
                Knot { anchor: Anchor::with_handles(r.p3, r.p2, r.p3), split: false },
            ];
            let mut keys = [Some(0), Some(2)];
            let restored = without_splits(&knots, &mut keys);
            assert_eq!(keys, [Some(0), Some(1)]);
            let restored = SubPath::new(restored, false);
            assert_eq!(restored.segment_count(), 1);
            let rejoined = restored.segment(0);
            for sample in 0..=8 {
                let t = f64::from(sample) / 8.0;
                assert!(rejoined.eval(t).distance(curve.eval(t)) < 1e-9, "{curve:?} at {t}");
            }
        }
    }

    /// A start between two anchors of a curve splits that curve there into two that trace it, and the
    /// new anchor comes first.
    #[test]
    fn start_nearest_splits_a_curve_where_it_passes_the_start() {
        let sp = ring();
        let old = sp.segment(0);
        let start = old.eval(0.3) + (old.eval(0.3) - Point::new(100.0, 100.0)) * 0.1;
        let out = start_nearest(sp.clone(), start, &sp);
        assert!(out.closed && out.anchors.len() == 5, "{out:?}");
        let t = old.nearest(start, 1e-9).t;
        assert!(out.anchors[0].p.distance(old.eval(t)) < 1e-9, "{out:?}");
        let (head, rest) = (out.segment(4), out.segment(0));
        for k in 0..=8 {
            let u = f64::from(k) / 8.0;
            assert!(head.eval(u).distance(old.eval(t * u)) < 1e-9);
            assert!(rest.eval(u).distance(old.eval(t + (1.0 - t) * u)) < 1e-9);
        }
        for i in 1..4 {
            assert_eq!(out.segment(i), sp.segment(i), "segment {i} stays");
        }
    }

    /// A start within [`START_SNAP`] of an anchor starts the ring at that anchor, with no anchor added.
    #[test]
    fn start_nearest_starts_at_an_anchor_near_the_start() {
        let sp = ring();
        let out = start_nearest(sp.clone(), Point::new(50.0, 100.0 + START_SNAP / 2.0), &sp);
        let mut want = sp.anchors.clone();
        want.rotate_left(2);
        assert_eq!(out.anchors, want);
    }

    /// A start on a straight side of a triangle adds a corner point there without handles, and the
    /// sides stay straight.
    #[test]
    fn start_nearest_splits_a_line_with_a_corner_point() {
        let sp = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(50.0, 80.0)], true);
        let out = start_nearest(sp.clone(), Point::new(40.0, -5.0), &sp);
        let want: Vec<Point> = [(40.0, 0.0), (100.0, 0.0), (50.0, 80.0), (0.0, 0.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        assert!(out.anchors.len() == 4 && out.anchors.iter().zip(&want).all(|(a, w)| a.p.distance(*w) < 1e-9), "{out:?}");
        assert!((0..4).all(|i| out.segment_is_line(i)), "{out:?}");
    }

    /// A ring whose last anchor lies on its first keeps its first anchor first, and gets no third
    /// anchor at that place.
    #[test]
    fn start_nearest_keeps_the_first_of_two_anchors_on_one_place() {
        let p = [(0.0, 0.0), (100.0, 0.0), (50.0, 80.0), (0.0, 0.0)].map(|(x, y)| Point::new(x, y));
        let sp = SubPath::polyline(&p, true);
        assert_eq!(start_nearest(sp.clone(), p[0], &sp), sp);
    }

    /// Of points equally near the start, the one earliest along the path before smoothing from its
    /// first anchor comes first, whatever the smoothed path's order. The center of a square is equally
    /// near the middle of each side. The square before smoothing starts at (-50, -50), so the middle
    /// of its first side, (0, -50), comes first, though the smoothed copy starts at (50, 50).
    #[test]
    fn start_nearest_breaks_a_tie_by_the_order_before_smoothing() {
        let p = [(-50.0, -50.0), (50.0, -50.0), (50.0, 50.0), (-50.0, 50.0)].map(|(x, y)| Point::new(x, y));
        let orig = SubPath::polyline(&p, true);
        let mut sp = orig.clone();
        sp.anchors.rotate_left(2);
        let out = start_nearest(sp, Point::new(0.0, 0.0), &orig);
        assert!(out.closed && out.anchors.len() == 5, "{out:?}");
        assert!(out.anchors[0].p.distance(Point::new(0.0, -50.0)) < 1e-9, "{out:?}");
        assert!(out.anchors[1].p.distance(p[1]) < 1e-9, "{out:?}");
    }

    /// An open path, and a start that is not a number, leave the path as it is.
    #[test]
    fn start_nearest_leaves_an_open_path_or_a_start_without_a_place() {
        let open = SubPath { closed: false, ..ring() };
        assert_eq!(start_nearest(open.clone(), Point::new(100.0, 50.0), &ring()), open);
        assert_eq!(start_nearest(ring(), Point::new(f64::NAN, 0.0), &ring()), ring());
    }

    #[test]
    fn retained_head_keeps_piece_key_indices_before_the_output_offset() {
        let points = [(0.0, 0.0), (80.0, 0.0), (100.0, 0.0), (100.0, 100.0), (200.0, 100.0)].map(Point::from);
        let sp = SubPath::polyline(&points, false);
        let near = |p: Point| p.distance(points[2]) <= 30.0;
        let mut keys = [Some(0), Some(2), Some(3), Some(4)];
        let knots: Vec<_> = sp.anchors.iter().map(|&anchor| Knot { anchor, split: false }).collect();
        let out = smooth_open(&knots, &[false, true, true, false, false], &near, Refit::new(30.0, 0.1, 0.0), 30.0, (true, &mut keys)).unwrap();
        assert!(out.iter().any(|a| !points.contains(&a.p)), "boundary segments split");
        for (source, key) in [points[0], points[2], points[3], points[4]].iter().zip(keys) {
            assert_eq!(out[key.expect("original corner survives")].p, *source);
        }
    }

    /// How many pieces `f` makes [`reach_samples`] measure on this thread.
    fn pieces_measured(f: impl FnOnce()) -> usize {
        let before = PIECES_MEASURED.get();
        f();
        PIECES_MEASURED.get() - before
    }

    /// Searching a curve 1,000,000 pt long under a drag of 1,000 points along it measures no more
    /// than one piece besides the drag's `MAX_REACH_PIECES`, counting the pieces it halves as well
    /// as those it samples, and a search with none of the drag's pieces left measures the curve
    /// once and gives one sample, whatever share of its own it has.
    #[test]
    fn searching_a_segment_under_a_drag_stays_within_its_budget() {
        let c = CubicBez::new(Point::new(0.0, 0.0), Point::new(300000.0, 0.0), Point::new(700000.0, 0.0), Point::new(1000000.0, 0.0));
        let pts: Vec<Point> = (0..1000).map(|i| Point::new(f64::from(i) * 1000.0, 0.0)).collect();
        let all = drag_stretches(&pts);
        let (mut budget, mut shared) = (MAX_REACH_PIECES, MAX_REACH_PIECES);
        let (mut first, mut second) = (vec![], vec![]);
        let measured = pieces_measured(|| reach_samples(c, (0.0, 1.0), (&pts, &all), 12.0, (&mut budget, &mut shared), &mut first));
        assert!(measured <= MAX_REACH_PIECES + 1, "{measured} pieces measured");
        assert!(first.len() <= measured && first.len() > 1, "{} samples", first.len());
        assert!(shared < 2, "{shared} pieces left");
        let mut fresh = MAX_REACH_PIECES;
        let again = pieces_measured(|| reach_samples(c, (0.0, 1.0), (&pts, &all), 12.0, (&mut fresh, &mut shared), &mut second));
        assert_eq!((again, second.len()), (1, 1), "the drag's pieces are spent, so the next search gives one sample");
    }

    /// One curved segment `w` pt wide from `(x, y)`, bowed `h` pt up.
    fn bow((x, y): (f64, f64), w: f64, h: f64) -> CubicBez {
        CubicBez::new(Point::new(x, y), Point::new(x + w / 3.0, y + h), Point::new(x + 2.0 * w / 3.0, y + h), Point::new(x + w, y))
    }

    /// An open subpath of the curved segments `segs`, each starting where the one before ends.
    fn chain(segs: &[CubicBez]) -> SubPath {
        let mut anchors: Vec<Anchor> = vec![];
        for s in segs {
            match anchors.last_mut() {
                Some(last) => *last = Anchor::with_handles(s.p0, last.h_in, s.p1),
                None => anchors.push(Anchor::with_handles(s.p0, s.p0, s.p1)),
            }
            anchors.push(Anchor::with_handles(s.p3, s.p2, s.p3));
        }
        SubPath::new(anchors, false)
    }

    /// A drag along two subpaths of 21,845 curved segments 100 pt long each, which share the search
    /// three pieces to a segment, and past a third of 1,000 curved segments far from the drag: every
    /// segment is measured whole and the whole drag measures no more than `MAX_REACH_PIECES` pieces
    /// past those, though each segment in reach would halve its pieces while its share lasts. Each
    /// segment in reach, the last one included, is halved once with its share of three, so the
    /// segments searched first leave the later ones their share.
    #[test]
    fn a_drag_over_many_curved_segments_measures_at_most_its_pieces_past_the_first_of_each() {
        let row = |(x, y): (f64, f64), n: u32| chain(&(0..n).map(|i| bow((x + f64::from(i) * 100.0, y), 100.0, 8.0)).collect::<Vec<_>>());
        let subs = [row((0.0, 0.0), 21_845), row((3_000_000.0, 0.0), 21_845), row((0.0, 1e6), 1000)];
        let pts = [Point::new(-10.0, 0.0), Point::new(6_000_000.0, 0.0)];
        let segments: usize = subs.iter().map(SubPath::segment_count).sum();
        assert_eq!(segments, 2 * 21_845 + 1000);
        let reach = DragReach::new(&pts, 12.0);
        let in_reach = segments_in_reach(&PathData::new(subs.to_vec()), &reach);
        assert_eq!(in_reach, 2 * 21_845, "the far segments are not counted");
        let share = (MAX_REACH_PIECES / in_reach).max(1);
        assert_eq!(share, 3);
        let mut shared = MAX_REACH_PIECES;
        let mut marks = vec![];
        let measured = pieces_measured(|| {
            for sp in &subs {
                marks.push(mark_reached(sp, &reach, (share, &mut shared)).1);
            }
        });
        assert!(measured >= segments && measured <= segments + MAX_REACH_PIECES, "{measured} pieces measured for {segments} segments");
        assert_eq!((measured, shared), (segments + 2 * in_reach, MAX_REACH_PIECES - 2 * in_reach), "every segment in reach is halved once");
        assert_eq!(marks[0].len(), 21_846, "one anchor more than its segments");
        assert!(marks[0].iter().all(|m| *m), "the first path's anchors are all on the drag");
    }

    /// More than `MAX_REACH_PIECES` short curved segments in reach are each measured once, and a
    /// segment searched after the drag's pieces are spent is still found in reach where only a
    /// narrow stretch of it, away from its middle, comes near the drag.
    #[test]
    fn every_curved_segment_is_searched_after_the_drags_pieces_run_out() {
        let n = 140_000;
        let tiny = chain(&(0..n).map(|i| bow((f64::from(i) * 4.0, 0.0), 4.0, 1.0)).collect::<Vec<_>>());
        let pts = [Point::new(0.0, 0.0), Point::new(f64::from(n) * 4.0, 0.0)];
        let reach = DragReach::new(&pts, 12.0);
        let share = (MAX_REACH_PIECES / segments_in_reach(&PathData::single(tiny.clone()), &reach).max(1)).max(1);
        let mut shared = MAX_REACH_PIECES;
        let measured = pieces_measured(|| {
            mark_reached(&tiny, &reach, (share, &mut shared));
        });
        assert_eq!(measured, 140_000, "each segment is measured whole once");
        // An arch 1,000 pt wide and 300 pt high, with the drag on it a quarter of the way along.
        let arch = CubicBez::new(Point::new(0.0, 0.0), Point::new(0.0, 400.0), Point::new(1000.0, 400.0), Point::new(1000.0, 0.0));
        let sp = chain(&[arch]);
        let hit = [arch.eval(0.25)];
        assert!(dist_to_polyline(&hit, arch.eval(0.5)) > 12.0, "the arch's middle is out of reach");
        let mut spent = 0;
        let (out, marked, added) = mark_reached(&sp, &DragReach::new(&hit, 12.0), (MAX_REACH_PIECES, &mut spent));
        assert_eq!(out.anchors.len(), 3, "{out:?}");
        assert_eq!((marked, added), (vec![false, true, false], vec![false, true, false]));
        assert!(out.anchors[1].p.distance(hit[0]) <= 12.0, "{out:?}");
    }

    /// A small piece of curve is measured only against the few stretches of a drag of 100,000
    /// points that come near it, and a drag of one point has that point as its stretch.
    #[test]
    fn a_small_piece_is_measured_against_the_stretches_near_it() {
        let pts: Vec<Point> = (0..100_000).map(|i| Point::new(f64::from(i) * 5.0, 0.0)).collect();
        let all = drag_stretches(&pts);
        let near = stretches_near(&pts, &all, Rect::new(1000.0, 3.0, 1004.0, 6.0), 12.0);
        assert_eq!(near, (197..=203).collect::<Vec<_>>());
        assert!((dist_to_stretches(&pts, &near, Point::new(1002.0, 5.0)) - 5.0).abs() < 1e-12);
        let one = [Point::new(10.0, 10.0)];
        assert_eq!(drag_stretches(&one), vec![0]);
        assert!((dist_to_stretches(&one, &[0], Point::new(13.0, 14.0)) - 5.0).abs() < 1e-12);
    }

    fn polyline(pts: &[(f64, f64)]) -> Vec<Anchor> {
        pts.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect()
    }

    /// A path of `n` smooth anchors 1 pt apart, along x and up and down by 3 pt, every segment
    /// curved; closed, the anchors go round a circle `n` pt long instead.
    fn wave(n: usize, closed: bool) -> SubPath {
        let anchors = (0..n)
            .map(|i| {
                let f = i as f64;
                if closed {
                    let r = n as f64 / std::f64::consts::TAU + f64::from(u8::from(i % 2 == 1)) * 3.0;
                    let a = f / n as f64 * std::f64::consts::TAU;
                    let (p, t) = (Point::new(r * a.cos(), r * a.sin()), kurbo::Vec2::new(-a.sin(), a.cos()) * 0.4);
                    Anchor::with_handles(p, p - t, p + t)
                } else {
                    let p = Point::new(f, f64::from(u8::from(i % 2 == 1)) * 3.0);
                    Anchor::with_handles(p, p - kurbo::Vec2::new(0.4, 0.0), p + kurbo::Vec2::new(0.4, 0.0))
                }
            })
            .collect();
        SubPath::new(anchors, closed)
    }

    /// The same drag measured against all of its stretches for every point and box.
    fn linear<'a>(pts: &'a [Point], radius: f64) -> DragReach<'a> {
        DragReach { grid: None, ..DragReach::new(pts, radius) }
    }

    /// How many stretch measures `f` made on this thread.
    fn stretch_tests(f: impl FnOnce()) -> usize {
        STRETCH_TESTS.with(|c| c.set(0));
        f();
        STRETCH_TESTS.with(std::cell::Cell::get)
    }

    /// A drag of 200 points over 200 pt of a curved path of 100,000 anchors measures the anchors
    /// and segments near the drag against the stretches near them, not every anchor and segment
    /// against every stretch (about 40 million measures), and smooths the path as measuring
    /// everything does.
    #[test]
    fn a_drag_over_a_long_path_measures_only_what_is_near_it() {
        let sp = wave(100_000, false);
        let pts: Vec<Point> = (0..200).map(|i| Point::new(50_000.0 + f64::from(i), 1.5)).collect();
        let reach = DragReach::new(&pts, 12.0);
        let pd = PathData::single(sp.clone());
        let mut in_reach = 0;
        let boxes = stretch_tests(|| in_reach = segments_in_reach(&pd, &reach));
        assert!(in_reach > 0 && boxes < 100_000, "{in_reach} segments in reach, {boxes} measures");
        let share = (MAX_REACH_PIECES / in_reach).max(1);
        let mut got = None;
        let marks = stretch_tests(|| got = Some(mark_reached(&sp, &reach, (share, &mut { MAX_REACH_PIECES }))));
        assert!(marks < 100_000, "{marks} measures");
        let refit = Refit::new(12.0, 2.5, SMOOTH_SMOOTHNESS);
        let smoothed = smooth_subpath(&sp, &reach, (share, &mut { MAX_REACH_PIECES }), refit);
        assert!(smoothed.is_some());
        let all = linear(&pts, 12.0);
        assert_eq!(segments_in_reach(&pd, &all), in_reach);
        assert_eq!(Some(mark_reached(&sp, &all, (share, &mut { MAX_REACH_PIECES }))), got);
        assert_eq!(smooth_subpath(&sp, &all, (share, &mut { MAX_REACH_PIECES }), refit), smoothed);
    }

    /// A drag smooths farther along the path as the Fidelity goes up from its default to the smooth end
    /// of the slider, no farther past it, and as far as at the default below it; it smooths in
    /// proportion to the Smoothness, and as much on screen at any zoom.
    #[test]
    fn the_spread_grows_with_the_fidelity() {
        let at = |fidelity: f64| smooth_spread(12.0, fidelity, SMOOTH_SMOOTHNESS);
        assert!(at(5.0) > at(2.5) && at(10.0) > at(5.0) && at(20.0) > at(10.0));
        assert_eq!((at(0.05), at(100.0)), (at(2.5), at(20.0)));
        assert_eq!(smooth_spread(12.0, 10.0, 0.0), 0.0);
        assert!((smooth_spread(12.0, 10.0, 2.0 * SMOOTH_SMOOTHNESS) - 2.0 * at(10.0)).abs() < 1e-9);
        assert!((smooth_spread(12.0 / 8.0, 10.0 / 8.0, SMOOTH_SMOOTHNESS) - at(10.0) / 8.0).abs() < 1e-9);
    }

    /// The middle of a segment that bends nowhere as tightly as [`TIGHT_BEND`] times the reach, split off
    /// at both ends, is left as it was, at the default and at the strongest smoothing, so the splits at
    /// its ends are taken out again and the drag adds no anchors.
    #[test]
    fn the_middle_of_a_gentle_curve_gets_no_anchors() {
        let shapes = [
            bow((0.0, 0.0), 300.0, 80.0),
            CubicBez::new((0.0, 0.0), (150.0, -70.0), (250.0, 70.0), (400.0, 0.0)),
            CubicBez::new((0.0, 0.0), (60.0, -40.0), (120.0, 40.0), (180.0, 0.0)),
        ];
        for (k, c) in shapes.into_iter().enumerate() {
            assert!(!bends_tightly(&chain(&[c]).anchors.contiguous(), TIGHT_BEND * 12.0), "shape {k} bends tightly");
            let middle = c.subsegment(0.3..0.7);
            let part = [
                Knot { anchor: Anchor::with_handles(middle.p0, middle.p0, middle.p1), split: true },
                Knot { anchor: Anchor::with_handles(middle.p3, middle.p2, middle.p3), split: true },
            ];
            for (fidelity, smoothness) in [(2.5, 50.0), (20.0, 100.0)] {
                let refit = Refit::new(12.0, fidelity, smoothness);
                let got = refit_part(&part, refit, 12.0, [false; 2], &mut []);
                assert!(got.is_none(), "shape {k}, Fidelity {fidelity}, Smoothness {smoothness}: {got:?}");
            }
        }
    }

    /// Splits of a curve and of a line that no refit used are taken out, two on one segment included,
    /// and the segments are what they were. A split where a refit changed the curve next to it stays.
    #[test]
    fn splits_no_refit_used_are_taken_out() {
        let sp = chain(&[bow((0.0, 0.0), 90.0, 60.0), CubicBez::new((90.0, 0.0), (90.0, 0.0), (150.0, 20.0), (150.0, 20.0))]);
        let (cut, added) = pt::insert_at(&sp, &[(0, 0.2), (0, 0.7), (1, 0.4)]);
        let mut knots: Vec<Knot> = cut.anchors.iter().enumerate().map(|(i, &anchor)| Knot { anchor, split: added.contains(&i) }).collect();
        let back = without_splits(&knots, &mut []);
        assert_eq!(back.len(), sp.anchors.len(), "{back:?}");
        for (a, b) in back.iter().zip(sp.anchors.iter()) {
            assert!(a.p == b.p && a.h_in.distance(b.h_in) < 1e-9 && a.h_out.distance(b.h_out) < 1e-9, "{a:?} {b:?}");
        }
        knots[1].anchor.h_out += kurbo::Vec2::new(0.0, 5.0);
        let kept = without_splits(&knots, &mut []);
        assert!(kept.iter().any(|a| a.p == knots[1].anchor.p), "{kept:?}");
    }

    /// Paths and drags of many shapes, a drag of one point, one far away, one with a stretch longer
    /// than the grid lists by cell, one with a point that is not a number, and reaches of 0 to 50 pt:
    /// the grid gives the same segments in reach, the same marks and the same smoothed path as
    /// measuring against the whole drag.
    #[test]
    fn the_drag_grid_gives_the_results_of_measuring_the_whole_drag() {
        let far = Point::new(1e7, -1e7);
        let paths = [
            ring(),
            wave(1500, false),
            wave(1500, true),
            SubPath::polyline(&(0..500).map(|i| Point::new(f64::from(i) * 2.0, f64::from(i % 3) * 4.0)).collect::<Vec<_>>(), false),
            SubPath::new(
                vec![Anchor::with_handles(Point::new(0.0, 0.0), Point::new(0.0, 0.0), Point::new(3e5, 4e5)), Anchor::corner(Point::new(1e6, 0.0))],
                false,
            ),
            SubPath::new(
                wave(200, true)
                    .anchors
                    .iter()
                    .map(|a| Anchor::with_handles(a.p + far.to_vec2(), a.h_in + far.to_vec2(), a.h_out + far.to_vec2()))
                    .collect(),
                true,
            ),
        ];
        let line = |from: (f64, f64), to: (f64, f64), n: u32| -> Vec<Point> {
            (0..=n).map(|i| Point::new(from.0, from.1).lerp(Point::new(to.0, to.1), f64::from(i) / f64::from(n))).collect()
        };
        let mut loop_drag: Vec<Point> =
            (0..400).map(|i| Point::new(100.0 + 120.0 * (f64::from(i) * 0.05).cos(), 120.0 * (f64::from(i) * 0.05).sin())).collect();
        loop_drag.extend(line((0.0, 0.0), (1500.0, 2.0), 50));
        let drags = [
            vec![Point::new(150.0, 100.0)],
            line((40.0, 90.0), (160.0, 110.0), 30),
            line((-100.0, 1.0), (1600.0, 2.0), 1500),
            loop_drag,
            line((5e6, 5e6), (5e6 + 10.0, 5e6), 5),
            vec![Point::new(0.0, 0.0), Point::new(1500.0, 3.0), Point::new(1500.0, 3.2), Point::new(10.0, 0.5)],
            vec![Point::new(10.0, 1.0), Point::new(f64::NAN, 0.0), Point::new(12.0, 1.0)],
            (0..1000).map(|i| Point::new(f64::from(i) * 0.01, 1.0)).collect(),
            line((far.x, far.y), (far.x + 300.0, far.y + 40.0), 80),
        ];
        for pts in &drags {
            for radius in [0.0, 0.5, 12.0, 50.0] {
                let (grid, all) = (DragReach::new(pts, radius), linear(pts, radius));
                for (k, sp) in paths.iter().enumerate() {
                    let pd = PathData::single(sp.clone());
                    let in_reach = segments_in_reach(&pd, &all);
                    assert_eq!(segments_in_reach(&pd, &grid), in_reach, "path {k}, reach {radius}, drag {:?}", pts.first());
                    let share = (MAX_REACH_PIECES / in_reach.max(1)).max(1);
                    assert_eq!(
                        mark_reached(sp, &grid, (share, &mut { MAX_REACH_PIECES })),
                        mark_reached(sp, &all, (share, &mut { MAX_REACH_PIECES })),
                        "path {k}, reach {radius}, drag {:?}",
                        pts.first()
                    );
                    let refit = Refit::new(radius, 2.5, SMOOTH_SMOOTHNESS);
                    let want = smooth_subpath(sp, &all, (share, &mut { MAX_REACH_PIECES }), refit);
                    assert_eq!(
                        smooth_subpath(sp, &grid, (share, &mut { MAX_REACH_PIECES }), refit),
                        want,
                        "path {k}, reach {radius}, drag {:?}",
                        pts.first()
                    );
                }
            }
        }
    }

    /// Replacing stretches of a list from its end, each one ending no later than where the one
    /// before started (sometimes on that item, sometimes with nothing or with more items), gives the
    /// list that [`Vec::splice`] gives.
    #[test]
    fn edits_from_the_end_match_splicing() {
        let mut seed = 0x2545_f491_u64;
        let mut next = |m: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % m.max(1)
        };
        for round in 0..200 {
            let items: Vec<usize> = (0..next(60) + 1).collect();
            let (mut want, mut got) = (items.clone(), EditsFromEnd::new(items.clone()));
            let mut end = items.len() - 1;
            loop {
                let hi = end.saturating_sub(next(3));
                let lo = hi.saturating_sub(next(6));
                let with: Vec<usize> = (0..next(5)).map(|j| 1000 * (round + 1) + j).collect();
                let Some(stretch) = want.get(lo..=hi).map(<[usize]>::to_vec) else { break };
                assert_eq!(got.get(lo, hi).map(<[usize]>::to_vec), Some(stretch), "round {round}");
                want.splice(lo..=hi, with.clone());
                got.replace(lo, hi, with);
                if lo == 0 {
                    break;
                }
                end = lo;
            }
            assert_eq!(got.finish(), want, "round {round}");
        }
    }

    /// Anchors on one point, anchors that are not numbers or are too far out to measure, and a
    /// zigzag of 100,001 anchors 1 pt high give no corner and do not fail; a square's four anchors
    /// are its corners, and an open path's ends never are.
    #[test]
    fn corners_are_found_only_where_the_path_turns_at_and_around_an_anchor() {
        assert_eq!(smooth_corners(&polyline(&[(5.0, 5.0); 4]), false, 12.0), vec![false; 4]);
        assert_eq!(smooth_corners(&polyline(&[(0.0, 0.0), (f64::NAN, 1.0), (10.0, 0.0)]), false, 12.0), vec![false; 3]);
        assert_eq!(smooth_corners(&polyline(&[(0.0, 0.0), (1e308, 0.0), (1e308, 1e308), (-1e308, 0.0)]), true, 12.0), vec![false; 4]);
        let zigzag: Vec<(f64, f64)> = (0..=100_000).map(|i| (f64::from(i), f64::from(i % 2))).collect();
        assert!(!smooth_corners(&polyline(&zigzag), false, 12.0).contains(&true));
        let square = polyline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        assert_eq!(smooth_corners(&square, true, 12.0), vec![true; 4]);
        assert_eq!(smooth_corners(&square, false, 12.0), vec![false, true, true, false]);
        assert_eq!(smooth_corners(&square, false, 0.0), vec![false, true, true, false], "with no reach the turn at the anchor decides");
        assert_eq!(smooth_corners(&square[..2], false, 12.0), vec![false; 2]);
    }

    /// A 90° bump 400 pt high cut into 1 pt segments, between two long straight segments: with a reach
    /// of 10 pt, and of 300 pt, where twice the reach passes the bump's 566 segments on each side, its
    /// top is a corner, and with a reach of 1,000 pt its top is not one, as the path turns by about 51°
    /// over that reach. The turns into and between 1 pt segments that follow two segments 1e16 pt long
    /// are corners too.
    #[test]
    fn a_bump_of_many_short_segments_is_a_corner_where_it_turns_over_the_reach() {
        let side = 400.0 * std::f64::consts::SQRT_2;
        let steps = side.ceil() as usize;
        let mut pts = vec![(-3000.0, 0.0)];
        pts.extend((0..steps).map(|j| {
            let f = j as f64 / steps as f64;
            (-400.0 + 400.0 * f, 400.0 * f)
        }));
        pts.extend((0..=steps).map(|j| {
            let f = j as f64 / steps as f64;
            (400.0 * f, 400.0 - 400.0 * f)
        }));
        pts.push((3000.0, 0.0));
        let anchors = polyline(&pts);
        let top = steps + 1;
        assert_eq!(anchors[top].p, Point::new(0.0, 400.0));
        assert!(smooth_corners(&anchors, false, 10.0)[top]);
        assert!(smooth_corners(&anchors, false, 300.0)[top]);
        let long = polyline(&[(0.0, 0.0), (1e16, 0.0), (0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 2.0)]);
        let corners = smooth_corners(&long, false, 0.5);
        assert!(corners[2] && corners[3] && corners[4], "{corners:?}");
        assert!(!smooth_corners(&anchors, false, 1000.0)[top]);
    }

    /// A 60° corner between two curved segments 1,000 pt long is found at a reach of 2 pt as it is
    /// when each segment is cut into a thousand pieces: the turns over the reach are measured along the
    /// curve near the anchor, not along a chord much longer than the reach.
    #[test]
    fn a_corner_between_long_curves_is_measured_along_them() {
        // The curves arrive along x and leave at 60° to it, each bending away from the other.
        let d = kurbo::Vec2::from_angle(-60f64.to_radians());
        let side = kurbo::Vec2::new(-d.y, d.x) * 1000.0;
        let v = Point::new(0.0, 0.0);
        let a = Anchor::with_handles(Point::new(-1000.0, 1000.0), Point::new(-1000.0, 1000.0), Point::new(-300.0, 1000.0));
        let b = Anchor::with_handles(v, Point::new(-300.0, 0.0), v + d * 300.0);
        let end = v + d * 1000.0 + side;
        let c = Anchor::with_handles(end, v + d * 300.0 + side, end);
        let long = [a, b, c];
        let fine: Vec<Anchor> = {
            let sp = SubPath::new(long.to_vec(), false);
            let mut pts = vec![];
            for i in 0..2 {
                let s = sp.segment(i);
                for j in 0..1000 {
                    let p = s.subsegment(f64::from(j) / 1000.0..f64::from(j + 1) / 1000.0);
                    if j == 0 && i == 0 {
                        pts.push(Anchor::with_handles(p.p0, p.p0, p.p1));
                    } else if let Some(last) = pts.last_mut() {
                        *last = Anchor::with_handles(last.p, last.h_in, p.p1);
                    }
                    pts.push(Anchor::with_handles(p.p3, p.p2, p.p3));
                }
            }
            pts
        };
        let at_v = |anchors: &[Anchor]| {
            let corners = smooth_corners(anchors, false, 2.0);
            anchors.iter().zip(corners).find(|(x, _)| x.p == v).map(|(_, c)| c)
        };
        assert_eq!(at_v(&fine), Some(true), "cut finely, the anchor is a corner");
        assert_eq!(at_v(&long), Some(true));
    }

    /// A line that meets a curve leaving with no handle, turning by 58° at the anchor and by about
    /// 57.53° over twice a reach of 0.02 pt: the anchor is a corner, measured either way along the path,
    /// as the stretch measured finely near the anchor covers twice the reach along the curve.
    #[test]
    fn a_corner_next_to_a_curve_without_a_handle_is_kept() {
        let at = 58f64.to_radians();
        let prev = Anchor::corner(Point::new(-100.0 * at.cos(), -100.0 * at.sin()));
        let v = Point::new(0.0, 0.0);
        let a = Anchor::with_handles(v, v, v);
        let end = Point::new(600.0, 600.0);
        let next = Anchor::with_handles(end, Point::new(200.0, 0.0), end);
        assert_eq!(smooth_corners(&[prev, a, next], false, 0.02), vec![false, true, false]);
        let back = |x: Anchor| Anchor::with_handles(x.p, x.h_out, x.h_in);
        assert_eq!(smooth_corners(&[back(next), back(a), back(prev)], false, 0.02), vec![false, true, false]);
    }

    /// A jagged closed path whose length is less than twice the reach: its jags are not corners,
    /// while a triangle that small keeps its three.
    #[test]
    fn a_small_jagged_loop_has_no_corners() {
        let ring: Vec<(f64, f64)> = (0..16)
            .map(|i| {
                let (a, r) = (f64::from(i) / 16.0 * std::f64::consts::TAU, if i % 2 == 0 { 3.0 } else { 2.0 });
                (r * a.cos(), r * a.sin())
            })
            .collect();
        let jags = polyline(&ring);
        let sp = SubPath::new(jags.clone(), true);
        assert!(subpath_len(&sp) < 24.0);
        assert_eq!(smooth_corners(&jags, true, 1e-6), vec![true; 16], "each jag turns sharply at its anchor");
        assert_eq!(smooth_corners(&jags, true, 12.0), vec![false; 16]);
        assert_eq!(smooth_corners(&polyline(&[(0.0, 0.0), (6.0, 0.0), (3.0, 5.196)]), true, 12.0), vec![true; 3]);
    }

    /// `sp` scaled by `k` about the origin.
    fn scaled(sp: &SubPath, k: f64) -> SubPath {
        let at = |p: Point| Point::new(p.x * k, p.y * k);
        SubPath::new(sp.anchors.iter().map(|a| Anchor { p: at(a.p), h_in: at(a.h_in), h_out: at(a.h_out), ..*a }).collect::<Vec<Anchor>>(), sp.closed)
    }

    /// The Smooth tool keeps a result that turns less, and not one that turns more with as many
    /// anchors, one that adds an anchor and keeps the outline, or one that is the path itself, at
    /// any size.
    #[test]
    fn the_smooth_tool_keeps_only_a_smoother_result() {
        let round = ring();
        let mut bumped = ring();
        bumped.anchors[1].translate(kurbo::Vec2::new(0.0, -25.0));
        let split = start_nearest(ring(), round.segment(0).eval(0.3), &round);
        assert_eq!(split.anchors.len(), 5, "{split:?}");
        for k in [1e-3, 1.0, 1e3] {
            let (round, bumped, split) = (scaled(&round, k), scaled(&bumped, k), scaled(&split, k));
            let reach = 12.0 * k;
            assert!(smoother(&bumped, &round, reach), "at {k}x a bump smoothed away is kept");
            assert!(!smoother(&round, &bumped, reach), "at {k}x a bump added is not kept");
            assert!(!smoother(&round, &split, reach), "at {k}x an anchor added on the outline is not kept");
            assert!(!smoother(&round, &round.clone(), reach), "at {k}x the same path is not kept");
        }
    }
}
