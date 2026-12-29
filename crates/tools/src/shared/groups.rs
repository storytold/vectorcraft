//! Which direction handles of the anchors at one place are the same handle.

use std::collections::HashMap;

use craft_geom::{Affine, Anchor, CubicBez, Point, SubPath};
use craft_pathops::addons::pathtools::COINCIDENCE;

use super::{PointIndex, backward, handle_reach, lies_along};

/// An anchor, with the segments on its two sides and the handles that can be shared.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    /// The anchor whose handles can follow an edit.
    pub anchor: Anchor,
    /// The incoming and the outgoing segment, each running away from the anchor. None at the end of an open path.
    pub edges: [Option<CubicBez>; 2],
    /// Whether its incoming and its outgoing handle take part.
    pub takes: [bool; 2],
}

impl Spot {
    /// Anchor `ai` of `sp`, with the handles that are longer than the tolerance.
    pub fn of(sp: &SubPath, ai: usize) -> Option<Self> {
        let last = sp.anchors.len().checked_sub(1)?;
        let segment = |seg: usize| (seg < sp.segment_count()).then(|| sp.segment(seg));
        let edges = [segment(if ai == 0 { last } else { ai - 1 }).map(|c| backward(&c)), segment(ai)];
        Some(Self { edges, ..Self::alone(*sp.anchors.get(ai)?) })
    }

    /// `anchor` without its segments.
    pub fn alone(anchor: Anchor) -> Self {
        let takes = [anchor.h_in, anchor.h_out].map(|end| end.distance(anchor.p) > COINCIDENCE);
        Self { anchor, edges: [None; 2], takes }
    }

    /// It where `m` puts it.
    pub fn placed_by(mut self, m: Affine) -> Self {
        let a = &mut self.anchor;
        (a.p, a.h_in, a.h_out) = (m * a.p, m * a.h_in, m * a.h_out);
        self.edges = self.edges.map(|edge| edge.map(|c| m * c));
        self
    }

    /// Where the handle on `side` ends.
    fn end(&self, side: usize) -> Point {
        if side == 1 { self.anchor.h_out } else { self.anchor.h_in }
    }

    /// Whether both its handles have a length and end at one place.
    fn at_one_place(&self) -> bool {
        self.takes == [true; 2] && self.anchor.h_in.distance(self.anchor.h_out) <= COINCIDENCE && self.end(0).distance(self.anchor.p) > COINCIDENCE
    }
}

/// The number of the group of each handle of `spots`, incoming and outgoing. The handles of a group move as one:
/// - those on one side of segments that lie on each other, which is also what tells apart the two handles of an anchor
///   that end at one place
/// - those that end at one place, on whichever side; an anchor with both handles there and no such segment takes part
///   with the one on the same side
///
/// Only handles that [`Spot::takes`] are put together, and only those of anchors at one place.
pub fn handle_groups(spots: &[Spot]) -> Vec<[usize; 2]> {
    let mut groups = Groups((0..spots.len() * 2).collect());
    let taking = || spots.iter().enumerate().flat_map(|(i, s)| [0, 1].into_iter().filter(move |side| s.takes[*side]).map(move |side| (i, s, side)));
    let edge = |i: usize, side: usize| spots.get(i).and_then(|s| s.edges[side]);
    let mut by_edge = vec![false; spots.len()];
    let mut join = |by_edge: &mut [bool], a: Handle, b: Handle| {
        groups.join(a, b);
        (by_edge[a.0], by_edge[b.0]) = (true, true);
    };
    // Two curves that are too far apart can each be near a third one, so every match counts. Equal ones are put
    // together first, so that a stack of them is one curve in the search for those nearby.
    let curves = taking().filter_map(|(i, s, side)| s.edges[side].map(|c| ([c.p0, c.p1, c.p2, c.p3], (i, side))));
    let curves = distinct(curves, |a, b| join(&mut by_edge, a, b));
    let near = PointIndex::new(curves.iter().filter_map(|&(i, side)| Some((edge(i, side)?.p2, (i, side)))).collect());
    for &(i, side) in &curves {
        let Some(c) = edge(i, side) else { continue };
        for &(j, other) in near.all_within(c.p2, handle_reach(&c)) {
            if j != i && edge(j, other).is_some_and(|d| lies_along(&c, &d)) {
                join(&mut by_edge, (i, side), (j, other));
            }
        }
    }
    // An anchor with both handles at one place takes part here only when no edge told the two apart.
    let ends = taking().filter(|&(i, s, _)| !(s.at_one_place() && by_edge[i]));
    let mut tips: Vec<(Point, Handle)> = vec![];
    for (both, side) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
        let alike = ends
            .clone()
            .filter(|&(_, s, other)| s.at_one_place() == both && other == side)
            .map(|(i, s, side)| ([s.end(side), s.anchor.p], (i, side)));
        let first = distinct(alike, |a, b| groups.join(a, b));
        tips.extend(first.into_iter().filter_map(|(i, side)| Some((spots.get(i)?.end(side), (i, side)))));
    }
    let near = PointIndex::new(tips.clone());
    for (end, (i, side)) in tips {
        let Some(s) = spots.get(i) else { continue };
        for &(j, other) in near.all_within(end, COINCIDENCE) {
            let same = |t: &Spot| t.anchor.p.distance(s.anchor.p) <= COINCIDENCE && (side == other || !s.at_one_place() && !t.at_one_place());
            if j != i && spots.get(j).is_some_and(same) {
                groups.join((i, side), (j, other));
            }
        }
    }
    (0..spots.len()).map(|i| [groups.of((i, 0)), groups.of((i, 1))]).collect()
}

/// A handle: its anchor's number, and 0 for the incoming or 1 for the outgoing one.
type Handle = (usize, usize);

/// The handles of `list` that have different points, and calls `join` for each other one with those that have the same
/// points. Both handles of one anchor are kept, since they are not joined to each other.
fn distinct<const N: usize>(list: impl IntoIterator<Item = ([Point; N], Handle)>, mut join: impl FnMut(Handle, Handle)) -> Vec<Handle> {
    let mut kept: HashMap<[[u64; 2]; N], Vec<Handle>> = HashMap::new();
    let mut out = vec![];
    for (points, handle) in list {
        let same = kept.entry(points.map(|p| [p.x.to_bits(), p.y.to_bits()])).or_default();
        if same.iter().all(|first| first.0 == handle.0) {
            same.push(handle);
            out.push(handle);
        } else {
            same.iter().for_each(|first| join(*first, handle));
        }
    }
    out
}

/// Disjoint sets of handles: for each one, another of its set, or itself for the one that stands for the set.
struct Groups(Vec<usize>);

impl Groups {
    fn of(&mut self, (i, side): (usize, usize)) -> usize {
        let mut at = 2 * i + side;
        while self.0[at] != at {
            // Each step halves the way for the next search.
            self.0[at] = self.0[self.0[at]];
            at = self.0[at];
        }
        at
    }

    fn join(&mut self, a: (usize, usize), b: (usize, usize)) {
        let (a, b) = (self.of(a), self.of(b));
        self.0[a.max(b)] = a.min(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::AnchorKind;

    const O: Point = Point::ORIGIN;

    /// An anchor at the origin with the segments to `ends`, incoming and outgoing: the handle here, the handle there
    /// and the other end.
    fn spot(ends: [[(f64, f64); 3]; 2]) -> Spot {
        let edges = ends.map(|[a, b, c]| CubicBez::new(O, a.into(), b.into(), c.into()));
        let anchor = Anchor { p: O, h_in: edges[0].p1, h_out: edges[1].p1, kind: AnchorKind::Corner };
        Spot { edges: edges.map(Some), ..Spot::alone(anchor) }
    }

    const EAST: [(f64, f64); 3] = [(30.0, 0.0), (70.0, 20.0), (100.0, 0.0)];
    const EAST_LOW: [(f64, f64); 3] = [(30.0, 0.0), (70.0, 60.0), (100.0, 80.0)];
    const NORTH: [(f64, f64); 3] = [(0.0, -30.0), (20.0, -70.0), (0.0, -100.0)];
    const SOUTH: [(f64, f64); 3] = [(0.0, 30.0), (20.0, 70.0), (0.0, 100.0)];

    /// Whether handles `a` and `b` (the anchor, the side) are in one group.
    fn together(spots: &[Spot], a: (usize, usize), b: (usize, usize)) -> bool {
        let groups = handle_groups(spots);
        groups[a.0][a.1] == groups[b.0][b.1]
    }

    #[test]
    fn a_handle_of_a_curve_that_differs_a_little_is_the_same_handle() {
        let moved = |by: f64| EAST.map(|(x, y)| if x == 100.0 { (x, y) } else { (x, y + by) });
        for (by, same) in [(0.0, true), (1.0, true), (4.0, false)] {
            let spots = [spot([NORTH, EAST]), spot([moved(by), SOUTH])];
            assert_eq!(together(&spots, (0, 1), (1, 0)), same, "{by}");
            assert!(!together(&spots, (0, 0), (1, 1)));
        }
    }

    #[test]
    fn curves_near_each_other_in_a_row_have_one_handle_in_any_order() {
        // 2.8 pt apart, the first two are two edges. Each of the others is near enough to its neighbors in the row.
        let spots = [0.0, 2.8, 1.0, 1.8].map(|by| {
            let long = [(100.0, by), (300.0, 20.0), (400.0, 0.0)];
            spot([NORTH, long])
        });
        assert!((1..4).all(|i| together(&spots, (0, 1), (i, 1))));
        assert!(!together(&spots[..2], (0, 1), (1, 1)));
    }

    /// The second anchor has both its handles at one place, and the first one's outgoing curve is its incoming one.
    #[test]
    fn a_shared_curve_tells_the_two_handles_at_one_place_apart() {
        let spots = [spot([NORTH, EAST]), spot([EAST, EAST_LOW])];
        assert!(together(&spots, (0, 1), (1, 0)));
        assert!(!together(&spots, (0, 1), (1, 1)));
        // A third shape on the other curve, whose handle ends there too, takes both along.
        let spots = [spots[0], spots[1], spot([EAST_LOW, SOUTH])];
        assert!(together(&spots, (0, 1), (1, 1)));
    }

    #[test]
    fn handles_that_end_at_one_place_go_together_without_a_shared_curve() {
        let long = [(30.0, 0.0), (300.0, 20.0), (400.0, 0.0)];
        assert!(together(&[spot([NORTH, EAST]), spot([long, SOUTH])], (0, 1), (1, 0)));
        // Of two handles at one place, the one on the same side does.
        let both = spot([long, long.map(|(x, y)| (x, -y))]);
        for spots in [[spot([NORTH, EAST]), both], [both, spot([NORTH, EAST])]] {
            let at = usize::from(!spots[1].at_one_place());
            assert!(together(&spots, (at, 1), (1 - at, 1)));
            assert!(!together(&spots, (at, 1), (1 - at, 0)));
        }
    }

    /// Both sides of an equal tip are available to an anchor with two handles there.
    #[test]
    fn equal_tips_keep_a_representative_on_each_side() {
        let tip = Point::new(30.0, 0.0);
        let at = |h_in, h_out| Spot::alone(Anchor { p: O, h_in, h_out, kind: AnchorKind::Corner });
        let spots = [at(tip, O), at(O, tip), at(tip, tip)];
        assert!(together(&spots, (1, 1), (2, 1)));
    }

    /// Each of the first two ends is near one of the last two, and those are near each other.
    #[test]
    fn every_handle_that_ends_nearby_is_in_the_group() {
        let spots = [(20.0, 0.0), (20.0001, 0.0048), (20.0002, 0.0015), (20.0003, 0.003)].map(|(x, y)| {
            let mut only = Spot::alone(Anchor::corner(O));
            (only.anchor.h_out, only.takes) = (Point::new(x, y), [false, true]);
            only
        });
        assert!((1..4).all(|i| together(&spots, (0, 1), (i, 1))));
    }

    /// The first anchor has one curve on both sides, as in a path that runs back along itself.
    #[test]
    fn a_curve_that_a_path_runs_along_twice_is_the_neighbors_curve_on_both_sides() {
        let twice = spot([EAST, EAST]);
        assert!(!together(&[twice], (0, 0), (0, 1)));
        for spots in [[twice, spot([NORTH, EAST])], [spot([NORTH, EAST]), twice]] {
            let at = usize::from(!spots[0].at_one_place());
            assert!([0, 1].iter().all(|side| together(&spots, (at, *side), (1 - at, 1))));
        }
    }

    #[test]
    fn handles_of_anchors_elsewhere_and_retracted_ones_stay_apart() {
        let mut away = spot([EAST, SOUTH]);
        away.anchor.p = Point::new(0.0, 1.0);
        away.edges = [None; 2];
        assert!(!together(&[spot([NORTH, EAST]), away], (0, 1), (1, 0)));
        let retracted = Spot::alone(Anchor::corner(O));
        assert_eq!(handle_groups(&[retracted, retracted]), [[0, 1], [2, 3]]);
    }

    #[test]
    fn a_spot_has_the_segments_beside_its_anchor() {
        let corners = [O, Point::new(10.0, 0.0), Point::new(10.0, 10.0)];
        let ends = |closed: bool, ai: usize| Spot::of(&SubPath::polyline(&corners, closed), ai).map(|s| s.edges.map(|e| e.map(|c| c.p3)));
        assert_eq!(ends(true, 0), Some([Some(corners[2]), Some(corners[1])]));
        assert_eq!(ends(false, 0), Some([None, Some(corners[1])]));
        assert_eq!(ends(false, 2), Some([Some(corners[1]), None]));
        assert_eq!(ends(true, 3), None);
    }
}
