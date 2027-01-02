//! Which stops of several gradients go together while one edit changes all of them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::GradientStop;

/// The number of sets of gradients that a stop keeps a mark for.
const MAX_MARKS: usize = 256;

/// The marks that pair a stop with stops of other gradients. A matching edit that changes the stop order or count
/// marks the stops of the edited gradients ([`StopMatcher`]), including stops without partners. The marks last for
/// the session. They are no part of what a stop paints, so all tags are equal.
#[derive(Clone, Debug, Default)]
pub struct StopTag {
    /// A mark for each set of gradients that such an edit changed, the latest last.
    marks: Option<Arc<[Mark]>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    /// The same number on the stops that go together.
    id: u64,
    /// The gradients that the edit changed.
    among: Among,
}

impl Mark {
    /// A mark that no stop has.
    fn new(among: Among) -> Self {
        Self { id: new_number(), among }
    }
}

/// A set of gradients that one edit changed together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Among {
    /// A later set has a higher number.
    number: u64,
    /// The number for the places of the gradients ([`StopMatcher::new`]). Several sets can have the same one, such as the top
    /// fills and the bottom fills of the same objects.
    places: u64,
}

impl Among {
    /// A set that no stop has a mark for.
    fn new(places: u64) -> Self {
        Self { number: new_number(), places }
    }

    /// The sets of gradients at `places` that `stops` have marks for.
    fn of(stops: &[GradientStop], places: u64) -> HashSet<Self> {
        let sets = stops.iter().flat_map(|stop| stop.selection_tag.marks()).map(|mark| mark.among);
        sets.filter(|among| among.places == places).collect()
    }
}

/// A number that no mark and no set of gradients has.
fn new_number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl PartialEq for StopTag {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl StopTag {
    fn marks(&self) -> &[Mark] {
        self.marks.as_deref().unwrap_or_default()
    }

    /// The mark that edits of the gradients `among` gave.
    fn mark_among(&self, among: Among) -> Option<Mark> {
        self.marks().iter().find(|mark| mark.among == among).copied()
    }

    /// Add `mark` in place of the one for the same gradients. The oldest marks beyond [`MAX_MARKS`] are dropped.
    fn add(&mut self, mark: Mark) {
        let others = self.marks().iter().filter(|old| old.among != mark.among).copied();
        let mut marks: Vec<Mark> = others.chain([mark]).collect();
        marks.drain(..marks.len().saturating_sub(MAX_MARKS));
        self.marks = Some(marks.into());
    }
}

/// Whether two lists of stops have the same marks, which their equality leaves out.
pub fn same_tags(a: &[GradientStop], b: &[GradientStop]) -> bool {
    a.iter().map(|stop| stop.selection_tag.marks()).eq(b.iter().map(|stop| stop.selection_tag.marks()))
}

/// Finds the stops of other gradients that go with those of one gradient.
#[derive(Clone, Debug)]
pub struct StopMatcher {
    /// The tags of that gradient's stops.
    found: Vec<StopTag>,
    /// The marks that [`Self::tag`] gives them and the stops that go with them.
    given: Vec<Mark>,
    /// The mark of the stop that the edit adds to each gradient.
    added: Mark,
    /// The gradients that the edit changes.
    among: Among,
}

impl StopMatcher {
    /// For an edit of the gradients with the stops `edited`. Its stop indices count in `stops`. `places` is a number for the
    /// places of these gradients. Art without editable stops has none of them, so adding such art keeps the same number.
    pub fn new<'a>(stops: &[GradientStop], edited: impl IntoIterator<Item = &'a [GradientStop]>, places: u64) -> Self {
        // The sets that all of the gradients are in. There are none when a place has another gradient than before.
        let mut sets = Among::of(stops, places);
        for other in edited {
            if sets.is_empty() {
                break;
            }
            let others = Among::of(other, places);
            sets.retain(|among| others.contains(among));
        }
        let among = sets.into_iter().max().unwrap_or_else(|| Among::new(places));
        let found: Vec<StopTag> = stops.iter().map(|stop| stop.selection_tag.clone()).collect();
        // A stop cloned from another one of its gradient has the same mark.
        let mut ids = HashSet::new();
        let given = found.iter().map(|tag| tag.mark_among(among).filter(|mark| ids.insert(mark.id)).unwrap_or_else(|| Mark::new(among))).collect();
        Self { found, given, added: Mark::new(among), among }
    }

    /// The tag of the stop that the edit adds to each gradient.
    pub fn added(&self) -> StopTag {
        StopTag { marks: Some(Arc::from([self.added])) }
    }

    /// For each stop that the edit's indices count, the index in `stops` of the one that goes with it: one that shares a
    /// mark with it. When edits in the same places marked both lists, the marks of the latest such set of gradients count
    /// first, and a stop with one of them and without a partner has none here either. The marks of all other sets count
    /// next. The stops left over go together in order, so without marks each goes with the one at its own index.
    pub fn matches(&self, stops: &[GradientStop]) -> Vec<Option<usize>> {
        let mut out = vec![None; self.found.len()];
        let mut taken = vec![false; stops.len()];
        // The latest set in the same places for which one edit marked both lists. They can have no mark in common: the stops
        // that went together may have been removed since.
        let here = Among::of(stops, self.among.places);
        let together = self.found.iter().flat_map(StopTag::marks).map(|mark| mark.among).filter(|among| here.contains(among)).max();
        // The marks of that set alone tell the partner of such a stop.
        let decided = |tag: &StopTag| together.is_some_and(|among| tag.mark_among(among).is_some());
        let ids = |tag: &StopTag, of_set: bool| -> Vec<u64> {
            if decided(tag) != of_set {
                return vec![];
            }
            tag.marks().iter().rev().filter(|mark| (Some(mark.among) == together) == of_set).map(|mark| mark.id).collect()
        };
        for of_set in [true, false] {
            let found: Vec<Vec<u64>> = self.found.iter().map(|tag| ids(tag, of_set)).collect();
            let others: Vec<Vec<u64>> = stops.iter().map(|stop| ids(&stop.selection_tag, of_set)).collect();
            pair(&found, &others, &mut out, &mut taken);
        }
        let mut rest = (0..stops.len()).filter(|i| !taken[*i] && !decided(&stops[*i].selection_tag));
        for (place, tag) in out.iter_mut().zip(&self.found) {
            if place.is_none() && !decided(tag) {
                *place = rest.next();
            }
        }
        out
    }

    /// Mark the stops of one of the gradients, whose partners `matches` names ([`Self::matches`]): those that go together
    /// get one mark in every gradient, and each other stop keeps its own or gets a new one. The marks for other sets of
    /// gradients stay.
    pub fn tag(&self, stops: &mut [GradientStop], matches: &[Option<usize>]) {
        let mut marks = vec![None; stops.len()];
        for (place, mark) in matches.iter().zip(&self.given) {
            if let Some(slot) = place.and_then(|i| marks.get_mut(i)) {
                *slot = Some(*mark);
            }
        }
        // The marks of the stops that go together. No other stop gets one of them.
        let mut ids: HashSet<u64> = self.given.iter().map(|mark| mark.id).collect();
        for (stop, mark) in stops.iter_mut().zip(marks) {
            let own = || stop.selection_tag.mark_among(self.among).filter(|mark| ids.insert(mark.id));
            let mark = mark.or_else(own).unwrap_or_else(|| Mark::new(self.among));
            stop.selection_tag.add(mark);
        }
    }
}

/// Give each stop that has no place in `out` yet one of `others` that is not `taken` and shares a mark with it: the one
/// at its own index, else the first. `found` and `others` hold the numbers of the marks that count for each stop.
fn pair(found: &[Vec<u64>], others: &[Vec<u64>], out: &mut [Option<usize>], taken: &mut [bool]) {
    for (i, (marks, other)) in found.iter().zip(others).enumerate() {
        if out[i].is_some() || taken[i] {
            continue;
        }
        let other: HashSet<&u64> = other.iter().collect();
        if marks.iter().any(|id| other.contains(id)) {
            (out[i], taken[i]) = (Some(i), true);
        }
    }
    let mut places = HashMap::new();
    for (i, marks) in others.iter().enumerate().filter(|(i, _)| !taken[*i]) {
        for id in marks {
            places.entry(*id).or_insert(i);
        }
    }
    for (place, marks) in out.iter_mut().zip(found).filter(|(place, _)| place.is_none()) {
        let partner = marks.iter().filter_map(|id| places.get(id).copied()).find(|i| !taken[*i]);
        if let Some(i) = partner {
            *place = Some(i);
            taken[i] = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use crate::gradient::{add_stop, move_stop, remove_stop};

    fn stops(offsets: &[f32]) -> Vec<GradientStop> {
        offsets.iter().map(|at| GradientStop::new(*at, Color::BLACK)).collect()
    }

    /// Run `edit` on each gradient, as an edit of all of them that counts in the first one does: with the stop of each
    /// that goes with stop `index` of the first. `places` is the number for the places of the gradients.
    fn edit_each(all: &mut [&mut Vec<GradientStop>], places: u64, index: usize, edit: impl Fn(&[GradientStop], usize) -> Vec<GradientStop>) {
        let matcher = StopMatcher::new(all[0], all.iter().map(|stops| stops.as_slice()), places);
        for stops in all.iter_mut() {
            let matches = matcher.matches(stops);
            matcher.tag(stops, &matches);
            if let Some(i) = matches[index] {
                **stops = edit(stops, i);
            }
        }
    }

    /// The stops of `to` that go with those of `from` in an edit of these two gradients.
    fn partners(from: &[GradientStop], to: &[GradientStop], places: u64) -> Vec<Option<usize>> {
        StopMatcher::new(from, [from, to], places).matches(to)
    }

    #[test]
    fn stops_without_tags_go_together_by_index() {
        let three = stops(&[0.0, 0.5, 1.0]);
        assert_eq!(partners(&three, &stops(&[0.0, 0.2, 0.4, 1.0]), 1), [Some(0), Some(1), Some(2)]);
        assert_eq!(partners(&three, &stops(&[0.0, 1.0]), 1), [Some(0), Some(1), None]);
        assert_eq!(partners(&three, &[], 1), [None, None, None]);
        assert!(partners(&[], &three, 1).is_empty(), "no stop to find a partner for");
    }

    /// The middle stop passes the third one in the first gradient alone. Each stop still goes with its partner, the one
    /// it passed included.
    #[test]
    fn a_move_past_a_neighbor_in_one_gradient_keeps_every_pair() {
        let (mut a, mut b) = (stops(&[0.0, 0.5, 0.6, 1.0]), stops(&[0.0, 0.5, 0.9, 1.0]));
        edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.7).0);
        assert_eq!(a.iter().map(|s| s.offset).collect::<Vec<_>>(), [0.0, 0.6, 0.7, 1.0]);
        assert_eq!(b.iter().map(|s| s.offset).collect::<Vec<_>>(), [0.0, 0.7, 0.9, 1.0]);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(2), Some(1), Some(3)]);
        assert_eq!(partners(&b, &a, 1), [Some(0), Some(2), Some(1), Some(3)], "counted in the other gradient");
        // The pairs stay with the stops in an edit of other gradients too.
        assert_eq!(partners(&a, &b, 2), [Some(0), Some(2), Some(1), Some(3)]);
        // Another move of the same stop keeps them as well.
        edit_each(&mut [&mut a, &mut b], 1, 2, |stops, i| move_stop(stops, i, 0.1).0);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(1), Some(2), Some(3)]);
    }

    /// Two gradients are edited together, and then one of them is edited with a third. The stops of the two still go together
    /// as before, in whichever gradient the index counts and whether or not the third one has marks.
    #[test]
    fn a_pair_outlasts_an_edit_with_another_gradient() {
        for (counts_in_other, other_has_marks) in [(true, false), (true, true), (false, false), (false, true)] {
            let (mut a, mut b) = (stops(&[0.0, 0.5, 0.6, 1.0]), stops(&[0.0, 0.5, 0.9, 1.0]));
            edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.7).0);
            let (mut c, mut d) = (stops(&[0.0, 0.2, 0.4, 1.0]), stops(&[0.0, 0.5, 0.6, 1.0]));
            if other_has_marks {
                edit_each(&mut [&mut c, &mut d], 2, 1, |stops, i| move_stop(stops, i, 0.3).0);
            }
            let mut both = if counts_in_other { [&mut c, &mut a] } else { [&mut a, &mut c] };
            edit_each(&mut both, 3, 3, |stops, i| move_stop(stops, i, 0.95).0);
            let what = format!("counts in the other: {counts_in_other}, which has marks: {other_has_marks}");
            assert_eq!(partners(&a, &b, 1), [Some(0), Some(2), Some(1), Some(3)], "{what}");
            assert_eq!(partners(&c, &a, 3), [Some(0), Some(1), Some(2), Some(3)], "{what}");
        }
    }

    /// Two gradients are edited together, and then one of them is edited with each of a hundred others. The stops of the
    /// two still go together as before.
    #[test]
    fn a_pair_outlasts_edits_with_many_other_gradients() {
        let (mut a, mut b) = (stops(&[0.0, 0.5, 0.6, 1.0]), stops(&[0.0, 0.5, 0.9, 1.0]));
        edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.7).0);
        for places in 2..102 {
            let mut other = stops(&[0.0, 0.2, 0.4, 1.0]);
            edit_each(&mut [&mut a, &mut other], places, 3, |stops, i| move_stop(stops, i, 0.95).0);
        }
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(2), Some(1), Some(3)]);
    }

    /// Two gradients are edited together. Then another gradient is in the place of the first one, as after the fills of an
    /// object change places, and is edited together with the second one. The stops of both pairs still go together as before,
    /// also after another edit of the first pair.
    #[test]
    fn a_pair_outlasts_an_edit_of_another_gradient_in_the_same_place() {
        let (mut a, mut b) = (stops(&[0.0, 0.5, 0.6, 1.0]), stops(&[0.0, 0.5, 0.9, 1.0]));
        edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.7).0);
        let mut other = stops(&[0.0, 0.2, 0.4, 1.0]);
        edit_each(&mut [&mut other, &mut b], 1, 3, |stops, i| move_stop(stops, i, 0.95).0);
        assert_eq!(partners(&other, &b, 1), [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(2), Some(1), Some(3)]);
        // The stop that passed its neighbor in the first gradient now passes it in the second one too.
        edit_each(&mut [&mut a, &mut b], 1, 2, |stops, i| move_stop(stops, i, 0.93).0);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(partners(&other, &b, 1), [Some(0), Some(2), Some(1), Some(3)]);
    }

    /// Two gradients are edited together, and the first one is copied, as when a fill is duplicated. The copy loses a stop and
    /// is edited together with the second gradient. The stops of the first two still go together as before.
    #[test]
    fn a_pair_outlasts_an_edit_with_a_copy_that_lost_a_stop() {
        let (mut a, mut b) = (stops(&[0.0, 0.5, 0.6, 1.0]), stops(&[0.0, 0.5, 0.9, 1.0]));
        edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.7).0);
        let mut copy = a.clone();
        copy.remove(2);
        edit_each(&mut [&mut copy, &mut b], 1, 0, |stops, i| move_stop(stops, i, 0.1).0);
        assert_eq!(partners(&copy, &b, 1), [Some(0), Some(2), Some(3)]);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(2), Some(1), Some(3)]);
    }

    /// A stop that was edited with many sets of gradients keeps only its latest marks, and they still give its partner.
    #[test]
    fn a_stop_keeps_the_marks_of_its_latest_edits() {
        let (mut a, mut b) = (stops(&[0.0, 0.5, 0.6, 1.0]), stops(&[0.0, 0.5, 0.9, 1.0]));
        edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.7).0);
        for places in 2..=MAX_MARKS as u64 + 10 {
            edit_each(&mut [&mut a, &mut b], places, 1, |stops, _| stops.to_vec());
        }
        let marks: Vec<usize> = a.iter().chain(&b).map(|stop| stop.selection_tag.marks().len()).collect();
        assert_eq!(marks, [MAX_MARKS; 8]);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(2), Some(1), Some(3)]);
    }

    /// The third stop of the first gradient, which the other one lacks, moves before its second one. It has no partner
    /// then, and the second one keeps its own.
    #[test]
    fn a_stop_that_the_other_gradient_lacked_has_no_partner() {
        let (mut a, mut b) = (stops(&[0.0, 0.5, 1.0]), stops(&[0.0, 1.0]));
        edit_each(&mut [&mut a, &mut b], 1, 2, |stops, i| move_stop(stops, i, 0.2).0);
        assert_eq!(partners(&a, &b, 1), [Some(0), None, Some(1)]);
        // Nothing is known of a gradient that the edit did not change.
        assert_eq!(partners(&a, &stops(&[0.0, 1.0]), 2), [Some(0), Some(1), None]);
        assert_eq!(partners(&a, &stops(&[0.0, 1.0]), 1), [Some(0), Some(1), None], "as for a gradient that got new stops");
        assert_eq!(partners(&stops(&[0.0, 1.0]), &b, 1), [Some(0), Some(1)], "as for a shown gradient that got new stops");
    }

    /// Both stops that have a partner are removed from the gradient with four stops. The other one keeps its two stops. The
    /// two that are left never went together with those, so they have no partner.
    #[test]
    fn stops_without_a_partner_have_none_after_the_last_pair_is_gone() {
        let (mut a, mut b) = (stops(&[0.0, 1.0]), stops(&[0.0, 0.2, 0.4, 1.0]));
        for _ in 0..2 {
            edit_each(&mut [&mut b, &mut a], 1, 0, |stops, i| remove_stop(stops, i).unwrap_or_else(|| stops.to_vec()));
        }
        assert_eq!((a.len(), b.iter().map(|s| s.offset).collect::<Vec<_>>()), (2, vec![0.4, 1.0]));
        assert_eq!(partners(&b, &a, 1), [None, None]);
        assert_eq!(partners(&a, &b, 1), [None, None], "counted in the other gradient");
    }

    /// Two pairs of gradients were edited for the same objects, as two fills of each object are. A gradient of one pair and a
    /// gradient of the other share no mark, so their stops go together by index until an edit changes both.
    #[test]
    fn gradients_marked_in_different_edits_of_the_same_objects_go_together_by_index() {
        let pair = || {
            let (mut a, mut b) = (stops(&[0.0, 0.5, 0.6, 1.0]), stops(&[0.0, 0.5, 0.9, 1.0]));
            edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.7).0);
            (a, b)
        };
        let ((mut a, b), (c, mut d)) = (pair(), pair());
        assert_eq!(partners(&a, &d, 1), [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(partners(&d, &a, 1), [Some(0), Some(1), Some(2), Some(3)], "counted in the other gradient");
        for (from, to) in [(&a, &b), (&c, &d)] {
            assert_eq!(partners(from, to, 1), [Some(0), Some(2), Some(1), Some(3)], "the gradients of one pair");
        }
        edit_each(&mut [&mut a, &mut d], 1, 1, |stops, i| move_stop(stops, i, 0.8).0);
        assert_eq!(partners(&a, &d, 1), [Some(0), Some(2), Some(1), Some(3)], "edited together");
    }

    #[test]
    fn added_stops_go_together_at_different_indices() {
        let (mut a, mut b) = (stops(&[0.0, 1.0]), stops(&[0.0, 0.2, 0.3, 1.0]));
        let matcher = StopMatcher::new(&a, [a.as_slice(), b.as_slice()], 1);
        for stops in [&mut a, &mut b] {
            let matches = matcher.matches(stops);
            matcher.tag(stops, &matches);
            *stops = add_stop(stops, GradientStop { selection_tag: matcher.added(), ..GradientStop::new(0.5, Color::BLACK) }).0;
        }
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(3), Some(1)]);
        assert_eq!(partners(&b, &a, 1), [Some(0), Some(2), None, Some(1), None], "stops without a partner");
    }

    /// Stops that one gradient's stops were cloned from have the same tag. The next edit tells them apart.
    #[test]
    fn clones_of_a_tagged_stop_get_tags_of_their_own() {
        let (mut a, mut b) = (stops(&[0.0, 0.5, 1.0]), stops(&[0.0, 0.5, 1.0]));
        edit_each(&mut [&mut a, &mut b], 1, 1, |stops, i| move_stop(stops, i, 0.4).0);
        for stops in [&mut a, &mut b] {
            let clone = GradientStop { offset: 0.8, ..stops[1].clone() };
            *stops = add_stop(stops, clone).0;
        }
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(1), Some(2), Some(3)]);
        edit_each(&mut [&mut a, &mut b], 1, 2, |stops, i| move_stop(stops, i, 0.1).0);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(1), Some(2), Some(3)]);
        edit_each(&mut [&mut a], 2, 1, |stops, i| move_stop(stops, i, 0.9).0);
        assert_eq!(partners(&a, &b, 1), [Some(0), Some(2), Some(1), Some(3)]);
    }

    #[test]
    fn a_tag_is_no_part_of_the_stop() {
        let plain = stops(&[0.0, 1.0]);
        let mut tagged = plain.clone();
        edit_each(&mut [&mut tagged], 1, 0, |stops, _| stops.to_vec());
        assert_eq!(tagged, plain);
        assert!(!same_tags(&tagged, &plain), "the tags differ");
        assert!(same_tags(&tagged, &tagged.clone()), "a clone keeps them");
        assert_eq!(serde_json::to_value(&tagged).unwrap(), serde_json::to_value(&plain).unwrap(), "no file holds them");
    }
}
