//! Keeping what a blend stores per key object with its key when keys are added, removed or
//! restacked: the anchor of the spine each key sits on, and the anchor the blend starts from.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use craft_geom::AnchorKind;
use craft_geom::kurbo::{Line, ParamCurveNearest};

use super::{Anchor, NodeId, ParamCurve, PathData, Point, Spine, SubPath, ambiguous_ids, center_of, keys_spread_along, pin_spine, stored_spine};
use crate::live::BlendSpec;
use crate::node::Node;

/// How near an end of a segment, as a fraction of the segment's size, a new key joins at its anchor.
const AT_ANCHOR: f64 = 1e-3;

/// How far a point no key sits on may lie from a new key and still become the key's point, as
/// [`super::SpreadLengths::anchor_at_length`] matches anchors.
const SAME_POINT: f64 = 0.01;

/// `spec` for `keys`, after an edit that began with the keys `old` and the spec `old_spec` added,
/// removed or restacked keys. `None` when the keys are the same ones in the same order, or when
/// the edit set what the blend stores per key itself.
///
/// - Each key keeps its anchor on the spine and its start anchor. An object that took the place of
///   a key takes both.
/// - A key that is gone leaves its point on the spine.
/// - A new key above or below all the others goes on from the end of an open spine with a straight
///   segment. Where the spine runs on past the last key there, it gets a point on that part
///   unless the end is less than twice as far away as the part is. On a closed spine it gets a
///   point on the stretch between the last key and the first. One between two keys gets a point on
///   the stretch of the spine between them.
///
/// A spine from Replace Spine is pinned first, as [`pin_spine`] does (which opens a closed one at
/// its first point), unless two or more keys are left, still spread evenly along it.
pub fn rekeyed_spec(old: &[Arc<Node>], old_spec: &BlendSpec, keys: &[Arc<Node>], spec: &BlendSpec) -> Option<BlendSpec> {
    let ids = |keys: &[Arc<Node>]| keys.iter().map(|k| k.id).collect::<Vec<_>>();
    let (were, are) = (ids(old), ids(keys));
    if were == are || ambiguous_ids(were) || ambiguous_ids(are) {
        return None;
    }
    let from = carried(old, keys);
    let mut out = spec.clone();
    if !spec.starts.is_empty() && spec.starts == old_spec.starts {
        out.starts = from.iter().map(|o| spec.starts.get((*o)?).copied().flatten()).collect();
        if out.starts.iter().all(Option::is_none) {
            out.starts.clear();
        }
    }
    if spec.no_spine == old_spec.no_spine
        && spec.spine == old_spec.spine
        && spec.key_anchors == old_spec.key_anchors
        && let Some((path, anchors)) = repinned(old, old_spec, keys, &from)
    {
        out.spine = Some(path);
        out.key_anchors = anchors.iter().map(|a| u32::try_from(*a).unwrap_or(u32::MAX)).collect();
    }
    (out != *spec).then_some(out)
}

/// The place in `old` each of `keys` takes over: its own, or that of the key it replaced. Keys
/// replaced others when as many new ones as old ones that are gone lie between the same two keys.
fn carried(old: &[Arc<Node>], keys: &[Arc<Node>]) -> Vec<Option<usize>> {
    let at: HashMap<NodeId, usize> = old.iter().enumerate().map(|(i, k)| (k.id, i)).collect();
    let mut from: Vec<Option<usize>> = keys.iter().map(|k| at.get(&k.id).copied()).collect();
    let mut kept = vec![false; old.len()];
    for i in from.iter().flatten() {
        if let Some(k) = kept.get_mut(*i) {
            *k = true;
        }
    }
    let mut i = 0;
    while i < from.len() {
        if from[i].is_some() {
            i += 1;
            continue;
        }
        let end = from[i..].iter().position(Option::is_some).map_or(from.len(), |n| i + n);
        let start = if i == 0 { 0 } else { from[i - 1].map_or(0, |p| p + 1) };
        let stop = from.get(end).copied().flatten().unwrap_or(old.len());
        if stop.checked_sub(start) == Some(end - i) && kept.get(start..stop).is_some_and(|k| !k.contains(&true)) {
            for (slot, o) in from[i..end].iter_mut().zip(start..stop) {
                *slot = Some(o);
            }
        }
        i = end;
    }
    from
}

/// The spine `old_spec` stores, pinned to `keys`, which take over the places `from` among `old`.
/// `None` without a stored spine, or when it cannot be pinned.
fn repinned(old: &[Arc<Node>], old_spec: &BlendSpec, keys: &[Arc<Node>], from: &[Option<usize>]) -> Option<(PathData, Vec<usize>)> {
    let stored = stored_spine(old_spec)?;
    // Keys spread evenly along a spine from Replace Spine before and after need no points of their own.
    // The one key left of a blend does, so that the next one added leaves it there.
    if keys.len() > 1
        && old_spec.key_anchors.is_empty()
        && Spine::new(stored).is_some_and(|sp| keys_spread_along(old, &sp) && keys_spread_along(keys, &sp))
    {
        return None;
    }
    // The one key left of a blend is still on its anchor. On a spine from Replace Spine that is the
    // first one.
    let (mut path, was) = pin_spine(old, old_spec).unwrap_or_else(|| {
        let was = if old_spec.key_anchors.is_empty() { vec![0] } else { old_spec.key_anchors.iter().map(|a| *a as usize).collect() };
        (stored.clone(), was)
    });
    let sp = path.subpaths.first_mut()?;
    if was.len() != old.len() || was.iter().any(|a| *a >= sp.anchors.len()) {
        return None;
    }
    // The point of a key that is gone stays where the spine was drawn, not where it was stored.
    for (k, a) in old.iter().zip(&was) {
        let c = center_of(k);
        if let Some(a) = sp.anchors.get_mut(*a).filter(|_| c.is_finite()) {
            a.translate(c - a.p);
        }
    }
    let centers: Vec<Point> = keys.iter().map(|k| center_of(k)).collect();
    if centers.iter().any(|c| !c.is_finite()) {
        return None;
    }
    let mut on: Vec<Option<usize>> = from.iter().map(|o| was.get((*o)?).copied()).collect();
    if on.iter().all(Option::is_none) {
        // None of the keys is left: the new ones spread along the spine.
        return Some((path, vec![]));
    }
    for (a, c) in on.iter().zip(&centers) {
        if let Some(a) = a.and_then(|a| sp.anchors.get_mut(a)) {
            a.translate(*c - a.p);
        }
    }
    // For each key, the next one that has its anchor before any new key does.
    let mut next = vec![None; on.len()];
    for i in (0..on.len().saturating_sub(1)).rev() {
        next[i] = if on[i + 1].is_some() { Some(i + 1) } else { next[i + 1] };
    }
    for (i, (c, after)) in centers.into_iter().zip(next).enumerate() {
        if on[i].is_none() {
            trade_anchors(sp, &mut on, i, after);
            let (at, added) = add_key(sp, &on, i, after, c);
            // No anchor lies past one added at the end.
            if added && at + 1 < sp.anchors.len() {
                for a in on.iter_mut().flatten().filter(|a| **a >= at) {
                    *a += 1;
                }
            }
            on[i] = Some(at);
        }
    }
    Some((path, on.into_iter().flatten().collect()))
}

/// Where a new key can join the spine: on `segments`, or past the open end `end`.
struct Stretch {
    segments: Vec<usize>,
    end: Option<usize>,
}

/// The part of an open spine with `last` as its last anchor that lies past the key at `at`, on the
/// other side of it from its neighbor's anchor `inner`. Without a neighbor `up` chooses the side.
fn outward(at: usize, inner: Option<usize>, up: bool, last: usize) -> Stretch {
    let up = inner.filter(|x| *x != at).map_or(up, |x| x < at);
    let segments: Range<usize> = if up { at..last } else { 0..at };
    Stretch { segments: segments.collect(), end: Some(if up { last } else { 0 }) }
}

/// Does closed spine `sp` stay in one place from anchor `a` to anchor `l`? Anchors past the last one
/// count on from the first.
fn same_place(sp: &SubPath, a: usize, l: usize) -> bool {
    let point = |a: usize| sp.anchors.get(a % sp.anchors.len().max(1)).map(|a| a.p);
    point(l).is_some_and(|q| (a..l).all(|b| sp.segment_is_line(b) && point(b).is_some_and(|p| p.distance(q) <= 1e-9)))
}

/// Before new key `i` joins closed spine `sp` between two keys in the same place: when the anchor of
/// the key below lies past that of the key above (key `next`), the two keys trade anchors. The new
/// key's anchor then follows the first and precedes the second, and the steps to and from it take
/// the straight segments there, not a lap round the spine.
fn trade_anchors(sp: &SubPath, on: &mut [Option<usize>], i: usize, next: Option<usize>) {
    let (Some(p), Some(q)) = (i.checked_sub(1), next) else { return };
    let (Some(below), Some(above)) = (on.get(p).copied().flatten(), on.get(q).copied().flatten()) else { return };
    // The first anchor lies past the last one.
    let end = if above < below { below } else { below + sp.anchors.len() };
    let alone = |a: usize| on.iter().filter(|o| **o == Some(a)).count() == 1;
    if sp.closed && same_place(sp, above, end) && alone(below) && alone(above) {
        on.swap(p, q);
    }
}

/// [`stretch`] on closed spine `sp`: segments counted on past its first anchor. As
/// [`super::Rail::new`] places keys, one whose anchor is not past the key before it sits a lap on,
/// unless it has an anchor of its own in the same place. Above the last key and below the first,
/// the ends of the stack meet.
fn lap(sp: &SubPath, on: &[Option<usize>], i: usize, next: Option<usize>) -> Range<usize> {
    let n = sp.anchors.len();
    let mut used = HashSet::new();
    let (mut before, mut after, mut last) = (None, None, None);
    for (k, a) in on.iter().enumerate() {
        let Some(a) = *a else { continue };
        let back = !used.insert(a);
        let at = if last.is_some_and(|l| a <= l && (back || !same_place(sp, a, l))) { a + n } else { a };
        last = Some(at);
        if k < i {
            before = last;
        }
        if next == Some(k) {
            after = last;
        }
    }
    let first = on.iter().find_map(|a| *a).unwrap_or(0);
    match (before, after) {
        (Some(p), Some(q)) => p.min(q)..p.max(q),
        // On to the first key, or to the end of the lap past it.
        (Some(p), None) => p..if first + n > p { first + n } else { 2 * n },
        (None, _) => {
            let from = last.unwrap_or(0) % n.max(1);
            from..if from < first { first } else { first + n }
        }
    }
}

/// The part of `sp` for new key `i`, between the keys before it, which all have an anchor in `on`,
/// and key `next`.
fn stretch(sp: &SubPath, on: &[Option<usize>], i: usize, next: Option<usize>) -> Stretch {
    let n = sp.anchors.len();
    if sp.closed {
        return Stretch { segments: lap(sp, on, i, next).map(|s| s % n.max(1)).collect(), end: None };
    }
    let anchor = |i: usize| on.get(i).copied().flatten();
    let before = i.checked_sub(1).and_then(anchor);
    let after = next.and_then(anchor);
    let last = n.saturating_sub(1);
    match (before, after) {
        (Some(p), Some(q)) => Stretch { segments: (p.min(q)..p.max(q)).collect(), end: None },
        (Some(p), None) => outward(p, i.checked_sub(2).and_then(anchor), true, last),
        (None, Some(q)) => {
            let beyond = next.and_then(|j| on.get(j + 1..)).and_then(|rest| rest.iter().find_map(|a| *a));
            outward(q, beyond, false, last)
        }
        (None, None) => Stretch { segments: (0..last).collect(), end: Some(last) },
    }
}

/// Give new key `i`, centered on `c`, an anchor of `sp`. Returns the anchor, and whether it was
/// added there, so that the ones from it on count one more.
fn add_key(sp: &mut SubPath, on: &[Option<usize>], i: usize, next: Option<usize>, c: Point) -> (usize, bool) {
    let n = sp.anchors.len();
    let place = stretch(sp, on, i, next);
    // How far the nearest place is, squared, its segment and where on it, and the segment's anchor
    // when it is at one.
    let mut best: Option<(f64, usize, f64, Option<usize>)> = None;
    for &seg in &place.segments {
        let cubic = sp.segment(seg);
        let size = (cubic.p1 - cubic.p0).hypot() + (cubic.p2 - cubic.p1).hypot() + (cubic.p3 - cubic.p2).hypot();
        let (near, p) = if sp.segment_is_line(seg) {
            let line = Line::new(cubic.p0, cubic.p3);
            let near = line.nearest(c, 1e-6);
            (near, line.eval(near.t))
        } else {
            // Relative to the segment, so that a huge one takes no more work than a small one.
            let near = cubic.nearest(c, (size * 1e-4).max(1e-6));
            (near, cubic.eval(near.t))
        };
        if best.is_none_or(|(d, ..)| near.distance_sq < d) {
            let at = [(cubic.p0, seg), (cubic.p3, seg + 1)].into_iter().find(|(end, _)| end.distance(p) <= size * AT_ANCHOR);
            best = Some((near.distance_sq, seg, near.t, at.map(|(_, a)| a % n)));
        }
    }
    // Going on from the end of the spine is shorter than going out to the key from there and back.
    if let (Some((distance_sq, ..)), Some(end)) = (best, place.end.and_then(|e| sp.anchors.get(e)))
        && c.distance(end.p) < 2.0 * distance_sq.sqrt()
    {
        best = None;
    }
    // The anchor the nearest place is at, or the end past which there is no segment.
    let anchor = match best {
        Some((_, seg, t, None)) => {
            let at = sp.insert_anchor(seg, t);
            if let Some(a) = sp.anchors.get_mut(at) {
                a.translate(c - a.p);
            }
            return (at, true);
        }
        Some((.., Some(anchor))) => anchor,
        None => place.end.or_else(|| i.checked_sub(1).and_then(|p| on.get(p).copied().flatten())).unwrap_or(n.saturating_sub(1)),
    };
    if !on.contains(&Some(anchor)) && sp.anchors.get(anchor).is_some_and(|a| a.p.distance(c) < SAME_POINT) {
        return (anchor, false);
    }
    let previous = anchor.checked_sub(1).or(sp.closed.then_some(n.saturating_sub(1)));
    let after = if place.end == Some(anchor) {
        anchor > 0
    } else {
        let on_side = |s: Option<usize>| s.is_some_and(|s| place.segments.contains(&s));
        // How much longer the spine gets by going to the key next to the anchor on that side.
        let longer = |other: usize| match (sp.anchors.get(anchor), sp.anchors.get(other)) {
            (Some(a), Some(b)) => b.p.distance(c) - b.p.distance(a.p),
            _ => f64::INFINITY,
        };
        match (on_side(previous), on_side(Some(anchor))) {
            (true, true) => longer((anchor + 1) % n) <= longer(previous.unwrap_or(0)),
            (before, _) => !before,
        }
    };
    (join(sp, anchor, after, c), true)
}

/// Add a point at `c` next to anchor `at` of `sp`, after or before it, with a straight segment
/// between the two; the handle of `at` on that side goes on from the new point. Returns the new
/// anchor.
fn join(sp: &mut SubPath, at: usize, after: bool, c: Point) -> usize {
    let mut new = Anchor::corner(c);
    if let Some(a) = sp.anchors.get_mut(at) {
        let (handle, moved) = if after { (&mut a.h_out, &mut new.h_out) } else { (&mut a.h_in, &mut new.h_in) };
        if *handle != a.p {
            *moved = c + (*handle - a.p);
            *handle = a.p;
            a.kind = AnchorKind::Corner;
        }
    }
    // The segment before a closed spine's first anchor is its last one.
    let to = if after {
        at + 1
    } else if at == 0 && sp.closed {
        sp.anchors.len()
    } else {
        at
    };
    sp.anchors.insert(to.min(sp.anchors.len()), new);
    to
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};

    use super::*;
    use crate::appearance::Appearance;
    use crate::blend::blend_key_transforms;
    use crate::live::BlendOrientation;

    fn key(id: u64, x: f64, y: f64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x - 5.0, y - 2.0, x + 5.0, y + 2.0)), Appearance::default()))
    }

    fn spec(points: &[(f64, f64)], closed: bool, key_anchors: &[u32]) -> BlendSpec {
        let points: Vec<Point> = points.iter().map(|p| Point::new(p.0, p.1)).collect();
        BlendSpec {
            orientation: BlendOrientation::AlignToPath,
            spine: Some(PathData::single(SubPath::polyline(&points, closed))),
            key_anchors: key_anchors.to_vec(),
            ..Default::default()
        }
    }

    /// The spine's points, to a millionth of a point.
    fn points(spec: &BlendSpec) -> Vec<(f64, f64)> {
        let round = |v: f64| (v * 1e6).round() / 1e6;
        spec.spine.as_ref().unwrap().subpaths[0].anchors.iter().map(|a| (round(a.p.x), round(a.p.y))).collect()
    }

    /// A spine that goes right and then down, with keys 1, 2 and 3 at its points and one bend.
    fn round_the_corner() -> (Vec<Arc<Node>>, BlendSpec) {
        let keys = vec![key(1, 0.0, 0.0), key(2, 100.0, 50.0), key(3, 100.0, 100.0)];
        (keys, spec(&[(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (100.0, 100.0)], false, &[0, 2, 3]))
    }

    #[test]
    fn a_key_above_the_last_goes_on_from_the_end_of_the_spine() {
        let (old, s) = round_the_corner();
        // Even one that lies back along the spine: the last key keeps its turn.
        for (x, y) in [(100.0, 160.0), (160.0, 100.0), (70.0, 60.0), (100.0, 100.0)] {
            let mut keys = old.clone();
            keys.push(key(9, x, y));
            let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
            assert_eq!(out.key_anchors, [0, 2, 3, 4], "({x}, {y})");
            assert_eq!(points(&out), [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (100.0, 100.0), (x, y)]);
            let (was, now) = (blend_key_transforms(&old, &s), blend_key_transforms(&keys, &out));
            assert_eq!((was.len(), now.len()), (3, 4));
            for (a, b) in was.iter().zip(&now) {
                let off = a.as_coeffs().iter().zip(b.as_coeffs()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                assert!(off < 1e-9, "({x}, {y}): {a:?}, {b:?}");
            }
        }
    }

    /// The spine runs on past the last key: a key beside that part gets a point on it, and one far
    /// off goes on from the spine's end.
    #[test]
    fn a_key_past_the_last_joins_the_rest_of_the_spine_when_that_is_shorter() {
        let old = vec![key(1, 0.0, 0.0), key(2, 100.0, 0.0)];
        let s = spec(&[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)], false, &[0, 1]);
        for (at, anchors, i) in [((150.0, 5.0), [0, 1, 2], 2), ((150.0, 500.0), [0, 1, 3], 3)] {
            let keys = [old[0].clone(), old[1].clone(), key(9, at.0, at.1)];
            let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
            assert_eq!((&out.key_anchors[..], points(&out)[i], points(&out).len()), (&anchors[..], at, 4));
        }
        // On top of an arch past the last key.
        let mut s = spec(&[(0.0, 0.0), (100.0, 0.0), (160.0, 0.0)], false, &[0, 1]);
        let a = &mut s.spine.as_mut().unwrap().subpaths[0].anchors;
        a[1].h_out = Point::new(100.0, 200.0);
        a[2].h_in = Point::new(160.0, 200.0);
        let out = rekeyed_spec(&old, &s, &[old[0].clone(), old[1].clone(), key(9, 130.0, 150.0)], &s).unwrap();
        assert_eq!(out.key_anchors, [0, 1, 2]);
    }

    #[test]
    fn a_key_below_the_first_goes_on_from_the_start_of_the_spine() {
        let (old, s) = round_the_corner();
        let mut keys = vec![key(8, -90.0, 0.0), key(9, -50.0, 0.0)];
        keys.extend(old.iter().cloned());
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!(out.key_anchors, [0, 1, 2, 4, 5]);
        assert_eq!(points(&out), [(-90.0, 0.0), (-50.0, 0.0), (0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (100.0, 100.0)]);
    }

    #[test]
    fn a_key_between_two_keys_gets_a_point_between_them() {
        let (old, s) = round_the_corner();
        for (at, want) in [
            // Beside the middle of a segment, on a bend, and on the first key.
            ((40.0, 10.0), vec![(0.0, 0.0), (40.0, 10.0), (100.0, 0.0), (100.0, 50.0), (100.0, 100.0)]),
            ((0.0, 0.0), vec![(0.0, 0.0), (0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (100.0, 100.0)]),
        ] {
            let keys = vec![old[0].clone(), key(9, at.0, at.1), old[1].clone(), old[2].clone()];
            let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
            assert_eq!((out.key_anchors.clone(), points(&out)), (vec![0, 1, 3, 4], want), "{at:?}");
        }
        let keys = vec![old[0].clone(), key(9, 100.0, 0.0), old[1].clone(), old[2].clone()];
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!((&out.key_anchors, &out.spine), (&vec![0, 1, 2, 3], &s.spine), "the bend is the key's point");
    }

    /// Keys whose anchors run back along the spine: the one above the last lies toward its start.
    #[test]
    fn keys_go_on_the_way_they_run_along_the_spine() {
        let (mut old, s) = round_the_corner();
        old.reverse();
        let s = BlendSpec { key_anchors: vec![3, 2, 0], ..s };
        let mut keys = old.clone();
        keys.push(key(9, -50.0, 0.0));
        keys.insert(0, key(8, 100.0, 160.0));
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!(out.key_anchors, [5, 4, 3, 1, 0]);
        assert_eq!(points(&out), [(-50.0, 0.0), (0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (100.0, 100.0), (100.0, 160.0)]);
    }

    #[test]
    fn removed_and_restacked_keys_leave_the_others_on_their_points() {
        let (old, mut s) = round_the_corner();
        s.starts = vec![Some(1), None, Some(2)];
        let out = rekeyed_spec(&old, &s, &[old[0].clone(), old[2].clone()], &s).unwrap();
        assert_eq!((&out.spine, &out.key_anchors, &out.starts), (&s.spine, &vec![0, 3], &vec![Some(1), Some(2)]));
        let out = rekeyed_spec(&old, &s, &[old[2].clone(), old[0].clone(), old[1].clone()], &s).unwrap();
        assert_eq!((&out.spine, &out.key_anchors, &out.starts), (&s.spine, &vec![3, 0, 2], &vec![Some(2), Some(1), None]));
        // Down to one key and back to two.
        let one = rekeyed_spec(&old, &s, &old[1..2], &s).unwrap();
        assert_eq!((&one.key_anchors, &one.starts), (&vec![2], &vec![]));
        let two = rekeyed_spec(&old[1..2], &one, &old[1..], &one).unwrap();
        assert_eq!((&two.key_anchors, &two.spine), (&vec![2, 3], &s.spine), "the point the key left is there for it");
        assert!(rekeyed_spec(&old, &s, &old, &s).is_none());
    }

    #[test]
    fn an_object_in_the_place_of_a_key_takes_its_point_and_start() {
        let (old, mut s) = round_the_corner();
        s.starts = vec![None, Some(3), None];
        let keys = [old[0].clone(), key(9, 100.0, 60.0), old[2].clone()];
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!((&out.key_anchors, &out.starts), (&s.key_anchors, &s.starts));
        assert_eq!(points(&out)[2], (100.0, 60.0));
    }

    #[test]
    fn what_the_edit_set_itself_is_left_alone() {
        let (old, s) = round_the_corner();
        let set = BlendSpec { key_anchors: vec![3, 2, 0], ..s.clone() };
        let reversed: Vec<_> = old.iter().rev().cloned().collect();
        assert!(rekeyed_spec(&old, &s, &reversed, &set).is_none());
        let plain = BlendSpec::default();
        assert!(rekeyed_spec(&old, &plain, &reversed, &plain).is_none(), "straight lines between the keys");
    }

    /// Keys go forward round a closed spine: one above the last goes on the stretch back to the
    /// first, whose segment closes the spine.
    #[test]
    fn a_key_joins_a_closed_spine_past_the_last_key() {
        let old = vec![key(1, 0.0, 0.0), key(2, 100.0, 0.0), key(3, 100.0, 100.0)];
        let s = spec(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)], true, &[0, 1, 2]);
        let mut keys = old.clone();
        keys.push(key(9, 40.0, 60.0));
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!((&out.key_anchors, points(&out)), (&vec![0, 1, 2, 3], vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (40.0, 60.0)]));
        assert!(out.spine.unwrap().subpaths[0].closed);
    }

    /// A copy in the same place as its key on a closed spine is drawn there with it: the steps between
    /// the two do not go round the spine.
    #[test]
    fn a_copy_in_place_on_a_closed_spine_adds_no_lap() {
        let old = vec![key(1, 0.0, 0.0), key(2, 100.0, 0.0), key(3, 100.0, 100.0)];
        let s = spec(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)], true, &[0, 1, 2]);
        let s = BlendSpec { spacing: crate::live::BlendSpacing::Steps(3), ..s };
        let keys = vec![old[0].clone(), old[1].clone(), key(9, 100.0, 0.0), old[2].clone()];
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!(out.key_anchors, [0, 1, 2, 3]);
        // The second key, three steps and its copy follow the first key and its three steps.
        for n in &crate::blend::blend_expand(&keys, &out)[4..9] {
            assert!(center_of(n).distance(Point::new(100.0, 0.0)) < 1e-6, "{:?}", center_of(n));
        }
        // A last key back at the first one's point still ends a lap.
        let round = vec![key(1, 0.0, 0.0), key(2, 0.0, 0.0)];
        let shared = BlendSpec { key_anchors: vec![0, 0], ..s.clone() };
        let three = vec![round[0].clone(), key(9, 0.0, 0.0), round[1].clone()];
        let shared = rekeyed_spec(&round, &shared, &three, &shared).unwrap();
        assert_eq!(shared.key_anchors, [0, 1, 0]);
        let halfway = center_of(&crate::blend::blend_expand(&three, &shared)[6]);
        assert!(halfway.distance(Point::ZERO) > 50.0, "{halfway:?}");
        // With the copy sent below its key, another key between the two is still there.
        let swapped = vec![keys[0].clone(), keys[2].clone(), keys[1].clone(), keys[3].clone()];
        let s = rekeyed_spec(&keys, &out, &swapped, &out).unwrap();
        let mut more = swapped.clone();
        more.insert(2, key(10, 100.0, 2.0));
        let out = rekeyed_spec(&swapped, &s, &more, &s).unwrap();
        assert_eq!(points(&out), [(0.0, 0.0), (100.0, 0.0), (100.0, 2.0), (100.0, 0.0), (100.0, 100.0)]);
    }

    /// Two keys in the same place on both sides of a closed spine's first point: one between them
    /// joins there, not on the rest of the spine.
    #[test]
    fn a_key_between_two_at_the_start_of_a_closed_spine_joins_there() {
        let old = vec![key(1, 100.0, 0.0), key(2, 0.0, 0.0), key(3, 0.0, 0.0)];
        let s = spec(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 0.0)], true, &[1, 0, 3]);
        let s = BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..s };
        let keys = [old[0].clone(), old[1].clone(), key(9, 60.0, 50.0), old[2].clone()];
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!(points(&out), [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 0.0), (60.0, 50.0)]);
        assert_eq!(out.key_anchors, [1, 3, 4, 0], "the two keys traded anchors");
        // The steps on both sides of the new key are halfway to it.
        let drawn = crate::blend::blend_expand(&keys, &out);
        for n in [&drawn[3], &drawn[5]] {
            assert!(center_of(n).distance(Point::new(30.0, 25.0)) < 1e-6, "{:?}", center_of(n));
        }
    }

    /// A closed spine from Replace Spine opens at its first point when it is pinned, so a key above
    /// the last goes on from its end.
    #[test]
    fn a_key_above_the_last_goes_on_from_a_closed_replaced_spine() {
        let old = vec![key(1, 0.0, 0.0), key(2, 100.0, 100.0), key(3, 0.0, 0.0)];
        let s = spec(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true, &[]);
        let mut keys = old.clone();
        keys.push(key(9, 0.0, -50.0));
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!(out.key_anchors, [0, 2, 4, 5]);
        assert_eq!(points(&out), [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 0.0), (0.0, -50.0)]);
        assert!(!out.spine.unwrap().subpaths[0].closed);
    }

    /// Restacked keys on a closed spine can lie back along it from the key before them. A key
    /// between two such keys gets its point on the side the steps between them follow.
    #[test]
    fn a_key_joins_a_closed_spine_where_its_neighbors_steps_run() {
        let old = vec![key(3, 100.0, 100.0), key(2, 100.0, 0.0), key(1, 0.0, 0.0)];
        let s = spec(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)], true, &[2, 1, 0]);
        let keys = [old[0].clone(), old[1].clone(), key(9, 50.0, 40.0), old[2].clone()];
        let out = rekeyed_spec(&old, &s, &keys, &s).unwrap();
        assert_eq!((&out.key_anchors, points(&out)), (&vec![3, 2, 1, 0], vec![(0.0, 0.0), (50.0, 40.0), (100.0, 0.0), (100.0, 100.0)]));
        // Above the last key it stays before the first one, though it lies nearer the far side.
        let keys = [old[0].clone(), old[1].clone(), key(9, 40.0, 60.0)];
        let s = BlendSpec { key_anchors: vec![2, 1], ..s };
        let out = rekeyed_spec(&old[..2], &s, &keys, &s).unwrap();
        assert_eq!((&out.key_anchors, points(&out)[2]), (&vec![3, 1, 2], (40.0, 60.0)));
    }

    /// A curve is split where the new key is nearest, and a point next to a curve's end takes the
    /// handle, so that the piece between the two is straight.
    #[test]
    fn a_curved_spine_keeps_its_handles() {
        let old = vec![key(1, 0.0, 0.0), key(2, 90.0, 0.0)];
        let mut s = spec(&[(0.0, 0.0), (90.0, 0.0)], false, &[0, 1]);
        let a = &mut s.spine.as_mut().unwrap().subpaths[0].anchors;
        a[0].h_out = Point::new(30.0, 40.0);
        a[1].h_in = Point::new(60.0, 40.0);
        let between = |x, y| rekeyed_spec(&old, &s, &[old[0].clone(), key(9, x, y), old[1].clone()], &s).unwrap();
        let out = between(45.0, 50.0);
        let a = &out.spine.as_ref().unwrap().subpaths[0].anchors;
        assert_eq!((a.len(), &out.key_anchors), (3, &vec![0, 1, 2]));
        assert!(a[1].p.distance(Point::new(45.0, 50.0)) < 1e-9 && a[1].has_in() && a[1].has_out(), "{a:?}");
        let out = between(0.0, 0.0);
        let a = &out.spine.as_ref().unwrap().subpaths[0].anchors;
        assert_eq!((a[0].h_out, a[1].p, a[1].h_out), (Point::ZERO, Point::ZERO, Point::new(30.0, 40.0)));
    }

    /// The keys of a spine from Replace Spine are spread evenly along it. Losing the last one
    /// leaves the others, and the spine, where they are.
    #[test]
    fn a_replaced_spine_is_pinned_when_its_keys_change() {
        let old = vec![key(1, 0.0, 0.0), key(2, 100.0, 0.0), key(3, 200.0, 0.0)];
        let s = spec(&[(0.0, 0.0), (200.0, 0.0)], false, &[]);
        let out = rekeyed_spec(&old, &s, &old[..2], &s).unwrap();
        assert_eq!((&out.key_anchors, points(&out)), (&vec![0, 1], vec![(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]));
        assert!(rekeyed_spec(&old, &s, &[old[0].clone(), old[2].clone()], &s).is_none(), "spread evenly without the middle one");
        let one = rekeyed_spec(&old, &s, &old[..1], &s).unwrap();
        assert_eq!(one.key_anchors, [0], "the last key left is pinned too");
        // One that was alone when the spine was replaced keeps the start of it.
        let below = [key(9, -50.0, 0.0), old[0].clone()];
        let two = rekeyed_spec(&old[..1], &s, &below, &s).unwrap();
        assert_eq!((&two.key_anchors, points(&two)), (&vec![0, 1], vec![(-50.0, 0.0), (0.0, 0.0), (200.0, 0.0)]));
        // A key moved off the spine bends it, and the bend stays when that key goes.
        let bent = vec![old[0].clone(), key(2, 100.0, 60.0), old[2].clone()];
        let out = rekeyed_spec(&bent, &s, &[bent[0].clone(), bent[2].clone()], &s).unwrap();
        assert_eq!((&out.key_anchors, points(&out)), (&vec![0, 2], vec![(0.0, 0.0), (100.0, 60.0), (200.0, 0.0)]));
    }
}
