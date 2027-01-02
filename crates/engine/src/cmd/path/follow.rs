//! Shared curves that stay shared while a handle moves or a segment bends: the other anchors at the same
//! places take the handle ends that changed (`follow` of `path.setHandle`, `path.moveHandles` and
//! `path.reshapeSegment`).

use super::edges::keeping_places;
use super::{AnchorAt, COINCIDENCE, anchor_in, canvas_anchor, listed_followers, listed_in, placed_by, write_handle_anchor};
use crate::EngineError;
use crate::cmd::oncanvas::holding;
use crate::cmd::{Result, Session, ok, switch_or};
use craft_geom::{Affine, Anchor, AnchorKind, CubicBez, Point, SubPath, Vec2};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use vectorcraft_doc::Node;
use vectorcraft_doc::hit::drawn_transform;
use vectorcraft_tools::shared::{Spot, backward, handle_groups, lies_along};

/// The change to a segment in the coordinates used to compare shared edges.
#[derive(Clone, Copy)]
pub(in crate::cmd) struct SegmentMotion {
    /// The segment before the edit.
    pub before: CubicBez,
    /// The segment after the edit.
    pub after: CubicBez,
}

impl SegmentMotion {
    /// The same motion with both curves running in the opposite direction.
    pub(in crate::cmd) fn reversed(self) -> Self {
        Self { before: backward(&self.before), after: backward(&self.after) }
    }

    /// The motion on a nearby edge, closing any gap that exceeds the new tolerance.
    pub(super) fn on(self, own: CubicBez) -> Self {
        if self.before == self.after {
            return Self { before: own, after: own };
        }
        let shifted = CubicBez::new(own.p0, self.after.p1 + (own.p1 - self.before.p1), self.after.p2 + (own.p2 - self.before.p2), own.p3);
        let after = if lies_along(&shifted, &self.after) { shifted } else { CubicBez::new(own.p0, self.after.p1, self.after.p2, own.p3) };
        Self { before: own, after }
    }

    /// Apply the handle offsets to a nearby edge, including exact matches when requested.
    pub(in crate::cmd) fn apply(self, sp: &mut SubPath, seg: usize, frame: Affine, include_exact: bool) -> bool {
        if seg >= sp.segment_count() {
            return false;
        }
        let own = frame * sp.segment(seg);
        if (!include_exact && own == self.before) || !lies_along(&own, &self.before) {
            return false;
        }
        if self.before == self.after {
            return true;
        }
        let CubicBez { p1: out, p2: incoming, .. } = self.on(own).after;
        let back = frame.inverse();
        let move_handle = |a: &mut Anchor, outgoing, to| {
            let from = end(a, outgoing);
            if frame * from != to {
                let to = back * to;
                let independent = (from - a.p).dot(to - a.p) <= 0.0;
                a.set_handle(outgoing, to, independent);
            }
        };
        let next = (seg + 1) % sp.anchors.len();
        if let Some(a) = sp.anchors.get_mut(seg) {
            move_handle(a, true, out);
        }
        if let Some(a) = sp.anchors.get_mut(next) {
            move_handle(a, false, incoming);
        }
        true
    }
}

/// An edit of handles or of curves that the anchors at the same places follow.
pub(in crate::cmd) struct Followed {
    /// The command ID used in parameter error messages.
    pub cmd: &'static str,
    /// The handles the edit places, those whose shape the others take first: the anchor, and the outgoing side.
    pub edited: Vec<(AnchorAt, bool)>,
    /// The edited anchors whose other handle the edit mirrors: it stays there, and the others take the ends in `edited` first.
    pub mirrored: BTreeSet<AnchorAt>,
    /// The edited anchors take each other's changes too.
    pub between_edited: bool,
    /// A smooth anchor that takes one handle end turns its other handle.
    pub turns: bool,
    /// The edit can make more than one undo step by itself.
    pub in_steps: bool,
}

/// Run `edit` with the params `p`, and then let the anchors listed in `follow` take the ends of the handles
/// that it moved or turned, all in one undo step. The anchors that it lists on edges keep their places on those
/// ([`keeping_places`]).
pub(in crate::cmd) fn keeping_shared(s: &mut Session, p: &Value, by: Followed, edit: impl Fn(&mut Session) -> Result<Value>) -> Result<Value> {
    keeping_places(s, p, by.cmd, |s, p| keeping_ends(s, p, &by, &edit))
}

/// [`keeping_shared`] for the ends of the handles.
fn keeping_ends(s: &mut Session, p: &Value, by: &Followed, edit: impl Fn(&mut Session) -> Result<Value>) -> Result<Value> {
    let (cmd, edited, mirrored) = (by.cmd, &by.edited, &by.mirrored);
    let (between_edited, turns, in_steps) = (by.between_edited, by.turns, by.in_steps);
    let listed = listed_in(s, p, "follow", cmd, |w, path, i| listed_followers(w, path, i, cmd))?;
    if listed.is_empty() && !between_edited {
        return if in_steps { crate::cmd::paint::edits_as_one(s, edit) } else { edit(s) };
    }
    let drawn = switch_or(p, "drawn", false, cmd)?;
    // Each anchor once, in the order the edit lists them, with the sides (incoming, outgoing) it places.
    let mut sides: BTreeMap<AnchorAt, (bool, bool)> = BTreeMap::new();
    let mut order = vec![];
    for &(at, out) in edited {
        let side = sides.entry(at).or_insert_with(|| {
            order.push(at);
            (false, false)
        });
        if out { side.1 = true } else { side.0 = true }
    }
    let mut followers = vec![];
    let mut seen = BTreeSet::new();
    for (id, set) in listed {
        for at in set.into_iter().map(|(si, ai)| (id, si, ai)).filter(|at| !sides.contains_key(at) && seen.insert(*at)) {
            followers.extend(canvas_spot(s, at, drawn)?.map(|a| (at, a)));
        }
    }
    crate::cmd::paint::edits_as_one(s, |s| {
        let before = order.iter().map(|at| canvas_spot(s, *at, drawn)).collect::<Result<Vec<_>>>()?;
        edit(s)?;
        let mut changed = vec![];
        for (at, before) in order.iter().zip(before) {
            if let Some((Spot { anchor: before, edges, .. }, after)) = before.zip(canvas_anchor(s, *at, drawn)?) {
                let sides = sides.get(at).copied().unwrap_or_default();
                changed.push((*at, Change { before, edges, after, sides, mirrored: mirrored.contains(at) }));
            }
        }
        write_followers(s, places(changed, &followers), between_edited, turns, drawn)
    })
}

/// [`canvas_anchor`] with the segments beside the anchor.
fn canvas_spot(s: &Session, (id, si, ai): AnchorAt, drawn: bool) -> Result<Option<Spot>> {
    if s.script_running() {
        return Err(EngineError::Busy);
    }
    let doc = &s.doc()?.doc;
    let path = doc.node(id).and_then(Node::anchor_path);
    let spot = path.and_then(|path| Spot::of(path.subpaths.get(si)?, ai));
    Ok(spot.map(|spot| if drawn { spot.placed_by(drawn_transform(doc, id)) } else { spot }))
}

/// An anchor that the edit changed.
#[derive(Clone, Copy)]
struct Change {
    before: Anchor,
    /// The segments beside it before the edit ([`Spot::edges`]).
    edges: [Option<CubicBez>; 2],
    after: Anchor,
    /// The handles the edit placed, incoming and outgoing. The other one can have turned with one of them.
    sides: (bool, bool),
    /// The other handle mirrors the placed one.
    mirrored: bool,
}

impl Change {
    /// The edit placed the handle `out`.
    fn places(&self, out: bool) -> bool {
        if out { self.sides.1 } else { self.sides.0 }
    }

    /// The handle `out` stays where the edit put it, whatever ended there before.
    fn keeps(&self, out: bool) -> bool {
        self.mirrored || self.places(out)
    }
}

/// The anchors at one place.
struct Place {
    edited: Vec<(AnchorAt, Change)>,
    followers: Vec<(AnchorAt, Spot)>,
}

/// The `edited` anchors by their places before the edit, each place's in their order, with the `followers` there.
fn places(edited: Vec<(AnchorAt, Change)>, followers: &[(AnchorAt, Spot)]) -> Vec<Place> {
    let mut edited: Vec<_> = edited.into_iter().enumerate().collect();
    // Sorted by place, so that each is compared with the ones near it only.
    edited.sort_by(|a, b| a.1.1.before.p.x.total_cmp(&b.1.1.before.p.x));
    // Where each edited anchor was, and its place in `found`.
    let mut at: Vec<(Point, usize)> = vec![];
    let mut found: Vec<Vec<(usize, (AnchorAt, Change))>> = vec![];
    for (order, item) in edited {
        let p = item.1.before.p;
        let near = at.iter().rev().take_while(|(q, _)| p.x - q.x <= COINCIDENCE).find(|(q, _)| p.distance(*q) <= COINCIDENCE);
        let i = near.map_or(found.len(), |(_, i)| *i);
        at.push((p, i));
        match found.get_mut(i) {
            Some(here) => here.push((order, item)),
            None => found.push(vec![(order, item)]),
        }
    }
    let mut places: Vec<Place> = found
        .into_iter()
        .map(|mut edited| {
            edited.sort_by_key(|(order, _)| *order);
            Place { edited: edited.into_iter().map(|(_, item)| item).collect(), followers: vec![] }
        })
        .collect();
    for (id, spot) in followers {
        let p = spot.anchor.p;
        let from = at.partition_point(|(q, _)| q.x < p.x - COINCIDENCE);
        let near = at.iter().skip(from).take_while(|(q, _)| q.x <= p.x + COINCIDENCE);
        let here = near.map(|(q, i)| (p.distance(*q), *i)).filter(|(d, _)| *d <= COINCIDENCE);
        if let Some(place) = here.min_by(|(d, _), (e, _)| d.total_cmp(e)).and_then(|(_, i)| places.get_mut(i)) {
            place.followers.push((*id, *spot));
        }
    }
    places
}

/// Write the anchors of `places` that [`settle`] changes, as one edit.
fn write_followers(s: &mut Session, places: Vec<Place>, between_edited: bool, turns: bool, drawn: bool) -> Result<Value> {
    let mut changes: Vec<(AnchorAt, Anchor, Anchor)> = vec![];
    for place in places {
        let edited: Vec<Change> = place.edited.iter().map(|(_, change)| *change).collect();
        let followers: Vec<Spot> = place.followers.iter().map(|(_, spot)| *spot).collect();
        let was = place.edited.iter().map(|(at, change)| (*at, change.after)).chain(place.followers.iter().map(|(at, spot)| (*at, spot.anchor)));
        let settled = settle(&edited, &followers, between_edited, turns);
        changes.extend(was.zip(settled).filter(|((_, was), now)| was != now).map(|((at, was), now)| (at, was, now)));
    }
    if changes.is_empty() {
        return ok();
    }
    let ids: BTreeSet<_> = changes.iter().map(|((id, ..), ..)| *id).collect();
    let doc = &s.doc()?.doc;
    let drawn_by: BTreeMap<_, _> = ids.iter().map(|id| (*id, if drawn { drawn_transform(doc, *id) } else { Affine::IDENTITY })).collect();
    holding(s, ids.iter().copied(), |s| {
        s.edit_with_unselected_geometry(
            "Reshape",
            |d, _| {
                for (at, was, now) in changes {
                    let Some(mut a) = anchor_in(d, at) else { continue };
                    let back = drawn_by.get(&at.0).copied().unwrap_or(Affine::IDENTITY).inverse();
                    let stored = placed_by(back, now);
                    // What stays keeps its exact coordinates.
                    let ends = [
                        (was.p, now.p, &mut a.p, stored.p),
                        (was.h_in, now.h_in, &mut a.h_in, stored.h_in),
                        (was.h_out, now.h_out, &mut a.h_out, stored.h_out),
                    ];
                    for (_, _, end, to) in ends.into_iter().filter(|(was, now, ..)| was != now) {
                        *end = to;
                    }
                    a.kind = now.kind;
                    write_handle_anchor(d, at, a)?;
                }
                Ok(())
            },
            |()| ids.iter().copied(),
        )
    })?;
    ok()
}

/// The end of a handle before and after the edit.
#[derive(Clone, Copy)]
struct End {
    from: Point,
    to: Point,
    /// It moved by more than its anchor did.
    moved: bool,
}

/// The end of handle `out` of `a`.
fn end(a: &Anchor, out: bool) -> Point {
    if out { a.h_out } else { a.h_in }
}

/// Whether handle `out` of `a` has a length.
fn extended(a: &Anchor, out: bool) -> bool {
    end(a, out).distance(a.p) > COINCIDENCE
}

/// Where the handles of the anchors of one place go.
struct Handles {
    /// The anchors before the edit.
    spots: Vec<Spot>,
    /// The group of handles that move as one that each anchor's incoming and outgoing handle is in ([`handle_groups`]).
    groups: Vec<[usize; 2]>,
    /// The handles of each group that have a length: the number of the anchor, and whether it is the outgoing one.
    members: Vec<Vec<(usize, bool)>>,
    /// The ends that the handles of each anchor take, incoming and outgoing.
    ends: Vec<[Option<End>; 2]>,
    /// The ends given so far: the group, and whether they moved.
    given: HashSet<(usize, bool)>,
}

impl Handles {
    fn new(spots: Vec<Spot>) -> Self {
        let groups = handle_groups(&spots);
        let mut members = vec![vec![]; 2 * spots.len()];
        for (i, (spot, groups)) in spots.iter().zip(&groups).enumerate() {
            for out in [false, true].into_iter().filter(|out| spot.takes[usize::from(*out)]) {
                members[groups[usize::from(out)]].push((i, out));
            }
        }
        let ends = vec![[None; 2]; spots.len()];
        Self { spots, groups, members, ends, given: HashSet::new() }
    }

    /// Where the handle `out` of anchor `i` goes.
    fn known(&self, i: usize, out: bool) -> Option<End> {
        *self.ends.get(i)?.get(usize::from(out))?
    }

    /// Gives `new`, the end of the handle `out` of anchor `i`, to the handles that move as one with it and have no end
    /// yet, or one that did not move when `new` did. Returns the anchors that took it.
    fn give(&mut self, (i, out): (usize, bool), new: End) -> Vec<usize> {
        let mut took = vec![];
        let Some(group) = self.groups.get(i).map(|groups| groups[usize::from(out)]) else { return took };
        // A group can have many handles, and only the first end for it changes any.
        if !self.given.insert((group, new.moved)) {
            return took;
        }
        for &(i, out) in self.members.get(group).into_iter().flatten() {
            let Some(known) = self.ends.get_mut(i).and_then(|ends| ends.get_mut(usize::from(out))) else { continue };
            if known.is_none_or(|e| new.moved && !e.moved) {
                *known = Some(new);
                took.push(i);
            }
        }
        took
    }

    /// The end of the handle of the smooth anchor `i` that turns with its other one, whose end moved, when nothing
    /// gives it one yet, and whether that is the outgoing one. `placed` is the anchor moved with the edit.
    fn turned_end(&self, i: usize, mut placed: Anchor) -> Option<(bool, End)> {
        let a = self.spots.get(i).map(|spot| &spot.anchor).filter(|a| a.kind == AnchorKind::Smooth)?;
        [true, false].into_iter().find_map(|out| {
            let to = self.known(i, out).filter(|e| e.moved)?.to;
            if !extended(a, !out) || self.known(i, !out).is_some() {
                return None;
            }
            placed.set_handle(out, to, false);
            Some((!out, End { from: end(a, !out), to: end(&placed, !out), moved: true }))
        })
    }

    /// `now` with the ends that the handles of anchor `i` take, on the sides that `takes` allows. A handle that did
    /// not move and is as near the shared one as before keeps its coordinates.
    fn with_ends(&self, i: usize, now: Anchor, takes: impl Fn(bool) -> bool) -> Anchor {
        let mut a = now;
        for out in [true, false].into_iter().filter(|out| takes(*out)) {
            let Some((e, spot)) = self.known(i, out).zip(self.spots.get(i)) else { continue };
            let keep = if e.moved { 0.0 } else { end(&spot.anchor, out).distance(e.from) + COINCIDENCE };
            if end(&now, out).distance(e.to) > keep {
                if out { a.h_out = e.to } else { a.h_in = e.to }
            }
        }
        if a != now && a.kind == AnchorKind::Smooth && !in_line(&a) {
            a.kind = AnchorKind::Corner;
        }
        a
    }
}

/// The anchors of one place after the edit that made the changes `edited`: those, then `followers`. Two handles that
/// were one before ([`handle_groups`]) still are, with the end that the edit placed or, for one it did not place, the end that the
/// first edited anchor gives them. A handle that the edit placed or mirrored stays there. A smooth anchor that takes the
/// end of one handle turns its other one when `turns`, and the handles of others that ended with that one follow. An
/// anchor whose handles are no longer in line becomes a corner.
fn settle(edited: &[Change], followers: &[Spot], between_edited: bool, turns: bool) -> Vec<Anchor> {
    let Some(first) = edited.first() else { return followers.iter().map(|spot| spot.anchor).collect() };
    let before = edited.iter().map(|change| Spot { edges: change.edges, ..Spot::alone(change.before) });
    let mut handles = Handles::new(before.chain(followers.iter().copied()).collect());
    for placed in [true, false] {
        for (i, change) in edited.iter().enumerate() {
            let Change { before, after, .. } = change;
            let by = after.p - before.p;
            for out in [true, false].into_iter().filter(|out| extended(before, *out) && change.places(*out) == placed) {
                let (from, to) = (end(before, out), end(after, out));
                let moved = (to - from - by).hypot() > craft_geom::EPS;
                // The other handles of the first anchor stay, and hold those that end with them. The mirror of a
                // placed handle leaves an end that one of those gave, also when only the mirror moved.
                let known = handles.known(i, out).is_some();
                if placed || i == 0 && !(change.mirrored && known) || moved && !known {
                    handles.give((i, out), End { from, to, moved });
                }
            }
        }
    }
    let placed = |a: &Anchor, change: &Change| {
        let shift = change.after.p - change.before.p;
        if shift == Vec2::ZERO { *a } else { placed_by(Affine::translate(shift), *a) }
    };
    let followers: Vec<_> = followers
        .iter()
        .map(|Spot { anchor: a, .. }| {
            let distance = |change: &Change| a.p.distance(change.before.p);
            let nearest = edited.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or(first);
            placed(a, nearest)
        })
        .collect();
    // Where each anchor that can turn is after the edit, by its number.
    let turning: Vec<Option<Anchor>> = edited
        .iter()
        .enumerate()
        .map(|(i, change)| (i > 0 && between_edited).then(|| placed(&change.before, first)))
        .chain(followers.iter().map(|now| Some(*now)))
        .collect();
    // The anchors to look at, the first listed one first. A turned handle can turn the next smooth anchor's: those that
    // take its end are looked at again.
    let mut ready: BTreeSet<usize> = (0..turning.len()).filter(|_| turns).collect();
    while let Some(i) = ready.pop_first() {
        if let Some((out, turned)) = turning.get(i).copied().flatten().and_then(|now| handles.turned_end(i, now)) {
            ready.extend(handles.give((i, out), turned));
        }
    }
    let mut settled = vec![first.after];
    settled.extend(
        edited
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, change)| if between_edited { handles.with_ends(i, change.after, |out| !change.keeps(out)) } else { change.after }),
    );
    settled.extend(followers.into_iter().enumerate().map(|(i, now)| handles.with_ends(edited.len() + i, now, |_| true)));
    settled
}

/// Whether the handles of `a` point opposite ways along one line, or one has no length.
pub(super) fn in_line(a: &Anchor) -> bool {
    let (u, v) = (a.h_in - a.p, a.h_out - a.p);
    let longer = u.hypot().max(v.hypot());
    u.hypot().min(v.hypot()) <= COINCIDENCE || u.cross(v).abs() <= 2.0 * COINCIDENCE * longer && u.dot(v) < 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(p: [f64; 2], h_in: [f64; 2], h_out: [f64; 2], kind: AnchorKind) -> Anchor {
        let [p, h_in, h_out] = [p, h_in, h_out].map(|[x, y]| Point::new(x, y));
        Anchor { p, h_in, h_out, kind }
    }

    fn near(a: Point, [x, y]: [f64; 2]) -> bool {
        a.distance(Point::new(x, y)) < 1e-9
    }

    /// The change of `before` to `after` by an edit that placed the outgoing handle, or with `out` false the incoming one.
    fn change(before: Anchor, after: Anchor, out: bool) -> Change {
        Change { before, edges: [None; 2], after, sides: (!out, out), mirrored: false }
    }

    /// [`super::settle`] for followers without segments.
    fn settle(edited: &[Change], followers: &[Anchor], between_edited: bool, turns: bool) -> Vec<Anchor> {
        let followers: Vec<_> = followers.iter().map(|a| Spot::alone(*a)).collect();
        super::settle(edited, &followers, between_edited, turns)
    }

    /// Four shapes around the origin, whose edges leave it to the left, down, right and up.
    const LEFT: [f64; 2] = [-10.0, 0.0];
    const DOWN: [f64; 2] = [0.0, 10.0];
    const RIGHT: [f64; 2] = [20.0, 0.0];
    const UP: [f64; 2] = [0.0, -10.0];
    const O: [f64; 2] = [0.0, 0.0];

    #[test]
    fn the_handles_that_ended_with_a_turned_one_follow_in_either_direction() {
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Smooth);
        let mut after = a;
        after.set_handle(true, Point::new(0.0, 20.0), false);
        assert!(near(after.h_in, [0.0, -10.0]));
        let b = anchor(O, RIGHT, UP, AnchorKind::Corner);
        let c = anchor(O, DOWN, LEFT, AnchorKind::Corner);
        let settled = settle(&[change(a, after, true)], &[b, c], true, true);
        assert_eq!(settled[0], after);
        assert!(near(settled[1].h_in, [0.0, 20.0]) && near(settled[1].h_out, UP));
        assert!(near(settled[2].h_out, [0.0, -10.0]) && near(settled[2].h_in, DOWN));
    }

    #[test]
    fn a_smooth_follower_turns_its_other_handle_and_the_next_shape_takes_that() {
        let a = anchor(O, UP, RIGHT, AnchorKind::Corner);
        let mut after = a;
        after.h_out = Point::new(0.0, 20.0);
        let b = anchor(O, RIGHT, LEFT, AnchorKind::Smooth);
        let c = anchor(O, LEFT, DOWN, AnchorKind::Corner);
        let settled = settle(&[change(a, after, true)], &[c, b], true, true);
        assert!(near(settled[2].h_out, [0.0, -10.0]));
        assert_eq!(settled[2].kind, AnchorKind::Smooth);
        assert_eq!(settled[1].h_in, settled[2].h_out);
        assert!(near(settled[1].h_out, DOWN));
        // Without turns only the shared end moves, and the smooth anchor becomes a corner.
        let settled = settle(&[change(a, after, true)], &[c, b], true, false);
        assert_eq!(settled[1], c);
        assert!(near(settled[2].h_in, [0.0, 20.0]) && near(settled[2].h_out, LEFT));
        assert_eq!(settled[2].kind, AnchorKind::Corner);
    }

    /// Each of many smooth followers turns the next one's handle, listed from the last one to the first.
    #[test]
    fn a_turn_passes_through_a_long_chain_in_any_order() {
        const LINKS: usize = 1000;
        // Handle `i` ends on the x axis, on the other side of the anchor from the one before it.
        let length = |i: usize| (10.0 + 0.01 * i as f64) * if i.is_multiple_of(2) { 1.0 } else { -1.0 };
        let on_x = |i: usize| [length(i), 0.0];
        let a = anchor(O, O, on_x(0), AnchorKind::Corner);
        let mut after = a;
        after.h_out = Point::new(0.0, 10.0);
        let followers: Vec<_> = (0..LINKS).rev().map(|i| anchor(O, on_x(i), on_x(i + 1), AnchorKind::Smooth)).collect();
        let settled = settle(&[change(a, after, true)], &followers, true, true);
        assert_eq!(settled.len(), LINKS + 1);
        for (i, turned) in (0..LINKS).rev().zip(&settled[1..]) {
            assert!(near(turned.h_in, [0.0, length(i)]) && near(turned.h_out, [0.0, length(i + 1)]), "{i}: {turned:?}");
            assert_eq!(turned.kind, AnchorKind::Smooth);
        }
    }

    /// Of several edited handles that ended at one point, one that did not move gives way to one that did, and the
    /// first of those that moved sets the end for the others.
    #[test]
    fn the_first_moved_end_from_a_point_is_the_one_taken() {
        let a = anchor(O, O, RIGHT, AnchorKind::Corner);
        let [first, second] = [[0.0, 20.0], [0.0, 30.0]].map(|h_out| anchor(O, O, h_out, AnchorKind::Corner));
        let settled = settle(&[change(a, a, true), change(a, first, true), change(a, second, true)], &[a], true, true);
        assert_eq!(settled, [a, first, second, first]);
    }

    /// Both handles of the edited anchor end at one point, and two followers have the curves of one each, so that all
    /// these handles are one. The followers' take the end of the placed handle, also when that one stays and only its
    /// mirror moves.
    #[test]
    fn the_mirror_of_a_placed_handle_does_not_take_its_place() {
        let curve = |y| CubicBez::new(Point::ORIGIN, Point::new(20.0, 0.0), Point::new(70.0, y), Point::new(100.0, y));
        let (of_mirror, of_placed) = (Some(curve(20.0)), Some(curve(80.0)));
        let a = anchor(O, RIGHT, RIGHT, AnchorKind::Corner);
        let followers = [of_mirror, of_placed].map(|edge| Spot { edges: [edge, None], ..Spot::alone(anchor(O, RIGHT, UP, AnchorKind::Corner)) });
        for (h_in, h_out) in [([-20.0, 0.0], RIGHT), ([-20.0, -10.0], [20.0, 10.0])] {
            let after = anchor(O, h_in, h_out, AnchorKind::Corner);
            let edit = Change { mirrored: true, edges: [of_mirror, of_placed], ..change(a, after, true) };
            let settled = super::settle(&[edit], &followers, false, false);
            assert_eq!(settled, [after, anchor(O, h_out, UP, AnchorKind::Corner), anchor(O, h_out, UP, AnchorKind::Corner)]);
        }
    }

    #[test]
    fn a_handle_shared_with_one_that_stays_does_not_turn() {
        // `b` is smooth on two curves of the corner `a`, and only one of them changes.
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Corner);
        let mut after = a;
        after.h_out = Point::new(0.0, 20.0);
        let b = anchor(O, RIGHT, LEFT, AnchorKind::Smooth);
        let settled = settle(&[change(a, after, true)], &[b], true, true);
        assert!(near(settled[1].h_in, [0.0, 20.0]) && near(settled[1].h_out, LEFT));
        assert_eq!(settled[1].kind, AnchorKind::Corner);
    }

    #[test]
    fn followers_move_with_the_anchor() {
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Smooth);
        let after = placed_by(Affine::translate((3.0, 4.0)), a);
        let b = anchor(O, RIGHT, UP, AnchorKind::Corner);
        let settled = settle(&[change(a, after, true)], &[b], true, true);
        assert!(near(settled[1].p, [3.0, 4.0]) && near(settled[1].h_in, [23.0, 4.0]) && near(settled[1].h_out, [3.0, -6.0]));
    }

    #[test]
    fn a_follower_moves_with_the_nearest_anchor_in_a_chain() {
        let id = |n| (vectorcraft_doc::NodeId(n), 0, 0);
        let at = |x, y| Anchor::corner(Point::new(x, y));
        let edited = [(1, 0.0, 1.0), (2, 0.0015, 2.0), (3, 0.003, 3.0)].map(|(n, x, y)| (id(n), change(at(x, 0.0), at(x, y), true)));
        let found = places(edited.to_vec(), &[(id(4), Spot::alone(at(0.003, 0.0)))]);
        let [place] = found.as_slice() else { panic!("expected one place") };
        let edited: Vec<_> = place.edited.iter().map(|(_, change)| *change).collect();
        let followers: Vec<_> = place.followers.iter().map(|(_, spot)| spot.anchor).collect();
        assert_eq!(settle(&edited, &followers, false, false), [at(0.0, 1.0), at(0.0015, 2.0), at(0.003, 3.0), at(0.003, 3.0)]);
    }

    #[test]
    fn a_retracted_follower_handle_stays_at_its_anchor() {
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Corner);
        let after = anchor(O, LEFT, O, AnchorKind::Corner);
        let follower = anchor(O, O, RIGHT, AnchorKind::Corner);
        let settled = settle(&[change(a, after, true)], &[follower], false, true);
        assert_eq!(settled, [after, Anchor::corner(Point::ORIGIN)]);
    }

    #[test]
    fn another_edited_anchor_takes_the_turned_handle() {
        // The bend of the curve to the right moves that handle of both, and only the smooth one turns.
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Smooth);
        let mut a_after = a;
        a_after.set_handle(true, Point::new(0.0, 20.0), false);
        let b = anchor(O, RIGHT, LEFT, AnchorKind::Corner);
        let mut b_after = b;
        b_after.h_in = Point::new(0.0, 20.0);
        let settled = settle(&[change(a, a_after, true), change(b, b_after, false)], &[], true, true);
        assert_eq!((settled[1].h_in, settled[1].h_out), (a_after.h_out, a_after.h_in));
        // The other way round, the smooth one keeps the end that the first anchor holds in place.
        let settled = settle(&[change(b, b_after, false), change(a, a_after, true)], &[], true, true);
        assert!(near(settled[1].h_in, LEFT));
        assert_eq!(settled[1].kind, AnchorKind::Corner);
    }

    #[test]
    fn a_handle_the_edit_placed_stays_there() {
        // The edit places the handle to the right of `a`, and the one to the left of `b`, which `a` has too.
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Corner);
        let mut a_after = a;
        a_after.h_out = Point::new(0.0, 20.0);
        let b = anchor(O, UP, LEFT, AnchorKind::Corner);
        let mut b_after = b;
        b_after.h_out = Point::new(-7.0, 7.0);
        let c = anchor(O, LEFT, DOWN, AnchorKind::Corner);
        let settled = settle(&[change(a, a_after, true), change(b, b_after, true)], &[c], true, true);
        assert_eq!(settled[..2], [a_after, b_after]);
        assert!(near(settled[2].h_in, [-7.0, 7.0]) && near(settled[2].h_out, DOWN));
    }

    #[test]
    fn handles_at_one_place_follow_by_their_sides() {
        let a = anchor(O, RIGHT, RIGHT, AnchorKind::Corner);
        let mut after = a;
        after.h_out = Point::new(0.0, 20.0);
        let settled = settle(&[change(a, after, true)], &[a], true, true);
        assert_eq!(settled[1], after);
    }

    /// The follower has both its handles at one place, and its incoming curve is the one that changes.
    #[test]
    fn a_shared_curve_decides_which_of_two_handles_at_one_place_follows() {
        let curve = |x: f64, y: f64| CubicBez::new(Point::ORIGIN, Point::new(RIGHT[0], RIGHT[1]), Point::new(70.0, y), Point::new(x, y));
        let (shared, other) = (curve(100.0, 0.0), curve(80.0, 60.0));
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Corner);
        let mut after = a;
        after.h_out = Point::new(0.0, 20.0);
        let edited = Change { edges: [None, Some(shared)], ..change(a, after, true) };
        let follower = Spot { edges: [Some(shared), Some(other)], ..Spot::alone(anchor(O, RIGHT, RIGHT, AnchorKind::Corner)) };
        let settled = super::settle(&[edited], &[follower], true, true);
        assert!(near(settled[1].h_in, [0.0, 20.0]) && near(settled[1].h_out, RIGHT), "{settled:?}");
    }

    /// A handle of the same curve that ended a little away takes the new end. One whose curve did not change stays there.
    #[test]
    fn a_handle_a_little_away_on_a_shared_curve_follows() {
        let curve = |x: f64, y: f64| {
            let side = x.signum();
            CubicBez::new(Point::ORIGIN, Point::new(x, y), Point::new(70.0 * side, 20.0), Point::new(100.0 * side, 0.0))
        };
        let a = anchor(O, LEFT, RIGHT, AnchorKind::Corner);
        let mut after = a;
        after.h_out = Point::new(0.0, 20.0);
        let edited = Change { edges: [Some(curve(-10.0, 0.0)), Some(curve(20.0, 0.0))], ..change(a, after, true) };
        let b = anchor(O, [20.0, 1.0], [-10.0, 1.0], AnchorKind::Corner);
        let follower = Spot { edges: [Some(curve(20.0, 1.0)), Some(curve(-10.0, 1.0))], ..Spot::alone(b) };
        let settled = super::settle(&[edited], &[follower], true, true);
        assert!(near(settled[1].h_in, [0.0, 20.0]) && near(settled[1].h_out, [-10.0, 1.0]), "{settled:?}");
    }

    #[test]
    fn anchors_are_grouped_by_place_with_the_first_edited_one_leading() {
        let id = |n: u64| (vectorcraft_doc::NodeId(n), 0, 0);
        let at = |x: f64| Anchor::corner(Point::new(x, 0.0));
        let edited = [(1, 5.0), (2, 0.0), (3, 4.999)].map(|(n, x)| (id(n), change(at(x), at(x), true))).to_vec();
        // The follower at 5.0015 is within the tolerance of the first edited anchor only.
        let found = places(edited, &[(4, 5.0015), (5, 0.0), (6, 2.0)].map(|(n, x)| (id(n), Spot::alone(at(x)))));
        let ids: Vec<(Vec<u64>, Vec<u64>)> = found
            .iter()
            .map(|p| (p.edited.iter().map(|((id, ..), ..)| id.0).collect(), p.followers.iter().map(|((id, ..), _)| id.0).collect()))
            .collect();
        assert_eq!(ids, [(vec![2], vec![5]), (vec![1, 3], vec![4])]);
    }
}
