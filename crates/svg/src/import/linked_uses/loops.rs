//! Which `<use>`s lead back to art around them, among elements that hold and link to each other. With the
//! links of those cut, no loop goes through a link that can be cut.

use std::collections::HashSet;

use crate::chunks;

/// The most steps [`Graph::leading_back`] may take up from elements to those around them, for each chunk of the
/// imported SVG: VectorCraft's own limit.
pub(super) const MAX_STEPS: usize = 10_000_000;

/// The most links a [`Graph`] may have for each chunk of the imported SVG, each of which takes about
/// [`LINK_BYTES`]: VectorCraft's own limit.
const MAX_LINKS: usize = 4_000_000;

/// About the most bytes that a link of a [`Graph`] takes while [`Graph::leading_back`] searches: in up to four graphs
/// at once, in two lists of each, which have room for four links when they hold one.
const LINK_BYTES: u64 = 1 << 10;

/// The most links a [`Graph`] may have in the drawing being imported: past [`MAX_LINKS`], as many as the free
/// memory has room for.
pub(super) fn most_links() -> usize {
    usize::try_from(chunks::available(MAX_LINKS as u64 * LINK_BYTES) / LINK_BYTES).unwrap_or(usize::MAX)
}

/// How an element leads to another.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Way {
    /// It holds it, or takes it for its paint, clip path, mask or filter.
    Holds,
    /// It takes it for a marker.
    Marker,
    /// It is a `<use>` that shows it by a link that can be cut.
    Shows,
}

impl Way {
    /// The way to an element named `name` that another takes.
    pub(super) fn to(name: &str) -> Self {
        if name == "marker" { Way::Marker } else { Way::Holds }
    }
}

/// Elements, by number, and what each leads to.
#[derive(Clone)]
pub(super) struct Graph {
    /// How many more links it may have; `None` once it was given too many.
    room: Option<usize>,
    /// The elements with the marker each takes: these links aren't in `to` and `from`.
    markers: Vec<(usize, usize)>,
    /// The patterns, masks, clip paths and filters.
    resources: Vec<usize>,
    /// The number of each element that each one leads to, and the `<use>` whose link leads there when it can
    /// be cut.
    to: Vec<Vec<(usize, Option<usize>)>>,
    /// What leads to each element, in the same way.
    from: Vec<Vec<(usize, Option<usize>)>>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    New,
    /// The search is in what the element leads to.
    Open,
    Done,
}

/// Where the search is.
struct Search {
    /// The number of the loops each element is in: two elements have the same one when each leads to the
    /// other.
    loops: Vec<usize>,
    states: Vec<State>,
    /// How many of the first elements that lead to each one the search needn't look at again.
    passed: Vec<usize>,
    /// The steps left.
    left: usize,
}

impl Graph {
    /// `count` elements with at most `most` links.
    pub(super) fn new(count: usize, most: usize) -> Self {
        Graph { room: Some(most), markers: vec![], resources: vec![], to: vec![vec![]; count], from: vec![vec![]; count] }
    }

    /// Element `n` is named `name`.
    pub(super) fn name(&mut self, n: usize, name: &str) {
        if matches!(name, "pattern" | "mask" | "clipPath" | "filter") {
            self.resources.push(n);
        }
    }

    /// Element `from` leads to `to`.
    pub(super) fn lead(&mut self, from: usize, to: usize, way: Way) {
        self.room = self.room.and_then(|room| room.checked_sub(1));
        if self.room.is_none() {
            return;
        }
        match way {
            Way::Holds => self.link(from, to, None),
            Way::Marker => self.markers.push((from, to)),
            Way::Shows => self.link(from, to, Some(from)),
        }
    }

    fn link(&mut self, from: usize, to: usize, by: Option<usize>) {
        if let (Some(next), Some(back)) = (self.to.get_mut(from), self.from.get_mut(to)) {
            next.push((to, by));
            back.push((from, by));
        }
    }

    /// The graph with the links to markers that are in no loop and, when `in_loops`, those in a loop with a
    /// pattern, mask, clip path or filter.
    fn with_markers(&self, in_loops: bool) -> Graph {
        let mut all = self.clone();
        for (from, to) in &self.markers {
            all.link(*from, *to, None);
        }
        let loops = all.loops(true);
        drop(all);
        let with_resource: HashSet<usize> = self.resources.iter().filter_map(|n| loops.get(*n).copied()).collect();
        let mut kept = self.clone();
        for (from, to) in &self.markers {
            let number = loops.get(*from);
            if number != loops.get(*to) || in_loops && number.is_some_and(|number| with_resource.contains(number)) {
                kept.link(*from, *to, None);
            }
        }
        kept
    }

    /// The `<use>`s whose links to cut, searching from `starts` and then from the other elements: each leads
    /// back to an element the search came through. `None` when that takes more than `most` steps, or there are
    /// too many links.
    ///
    /// usvg draws no marker inside itself, so a loop through markers alone ends. One through a pattern, mask,
    /// clip path or filter too is refused ([`circles`](super::super::circles)), so it is cut when it is still
    /// there without the links that are cut anyway.
    pub(super) fn leading_back(&self, starts: &[usize], most: usize) -> Option<HashSet<usize>> {
        self.room?;
        if self.markers.is_empty() {
            return self.cut(starts, most);
        }
        let mut cut = self.with_markers(false).cut(starts, most)?;
        let mut rest = self.clone();
        for links in rest.to.iter_mut().chain(&mut rest.from) {
            links.retain(|(_, by)| by.is_none_or(|by| !cut.contains(&by)));
        }
        cut.extend(rest.with_markers(true).cut(starts, most)?);
        Some(cut)
    }

    /// [`Graph::leading_back`] without the links to markers.
    fn cut(&self, starts: &[usize], most: usize) -> Option<HashSet<usize>> {
        // Elements that hold or take each other in a loop count as one.
        let rings = self.loops(false);
        let mut graph = Graph::new(rings.len(), 0);
        for (from, links) in rings.iter().zip(&self.to) {
            for (to, by) in links {
                if let Some(to) = rings.get(*to).filter(|to| *to != from || by.is_some()) {
                    graph.link(*from, *to, *by);
                }
            }
        }
        let starts = starts.iter().filter_map(|start| rings.get(*start)).chain(&rings);
        graph.search(starts.copied(), most)
    }

    /// [`Graph::cut`] where every loop has a link that can be cut. An element of a loop is entered
    /// after those of the loop that hold or take it, so each loop closes at a link that can be cut.
    fn search(&self, starts: impl Iterator<Item = usize>, most: usize) -> Option<HashSet<usize>> {
        let count = self.to.len();
        let mut search = Search { loops: self.loops(true), states: vec![State::New; count], passed: vec![0; count], left: most };
        let mut cut = HashSet::new();
        for start in starts {
            while search.is_new(start) {
                // Each element the search is in, with how many of its links are done.
                let mut open = vec![(self.enter(start, &mut search)?, 0)];
                while let Some((at, done)) = open.last_mut() {
                    let Some(&(to, by)) = self.to.get(*at).and_then(|links| links.get(*done)) else {
                        search.set(*at, State::Done);
                        open.pop();
                        continue;
                    };
                    if search.is_new(to) {
                        // This link is looked at again later: an element around `to` may be entered first.
                        open.push((self.enter(to, &mut search)?, 0));
                        continue;
                    }
                    if search.states.get(to) == Some(&State::Open) {
                        cut.extend(by);
                    }
                    *done += 1;
                }
            }
        }
        Some(cut)
    }

    /// Open `wanted`, or the outermost element not met yet that holds or takes it in a loop with it.
    fn enter(&self, wanted: usize, search: &mut Search) -> Option<usize> {
        let number = search.loops.get(wanted).copied();
        let mut at = wanted;
        loop {
            let around = self.from.get(at).map(Vec::as_slice).unwrap_or_default();
            let mut passed = search.passed.get(at).copied().unwrap_or_default();
            let mut next = None;
            while let Some((from, by)) = around.get(passed) {
                search.left = search.left.checked_sub(1)?;
                if by.is_none() && search.is_new(*from) && search.loops.get(*from).copied() == number {
                    next = Some(*from);
                    break;
                }
                passed += 1;
            }
            if let Some(old) = search.passed.get_mut(at) {
                *old = passed;
            }
            let Some(from) = next else { break };
            at = from;
        }
        search.set(at, State::Open);
        Some(at)
    }

    /// The number of the loops each element is in, that of one of their elements (Kosaraju's strongly
    /// connected components, without recursion). Links that can be cut count when `with_cut`.
    fn loops(&self, with_cut: bool) -> Vec<usize> {
        let count = self.to.len();
        let counts = |link: &&(usize, Option<usize>)| with_cut || link.1.is_none();
        let links = |n: usize| self.to.get(n).map(Vec::as_slice).unwrap_or_default().iter().filter(counts);
        let mut met = vec![false; count];
        // The elements, each after what it leads to outside its loops.
        let mut done = Vec::with_capacity(count);
        for start in 0..count {
            if !meet(&mut met, start) {
                continue;
            }
            let mut open = vec![(start, links(start))];
            while let Some((at, left)) = open.last_mut() {
                let Some(&(to, _)) = left.next() else {
                    done.push(*at);
                    open.pop();
                    continue;
                };
                if meet(&mut met, to) {
                    open.push((to, links(to)));
                }
            }
        }
        let mut loops: Vec<usize> = (0..count).collect();
        let mut todo = vec![];
        for start in done.into_iter().rev() {
            todo.push(start);
            while let Some(at) = todo.pop() {
                // `met` is set for each element here, and cleared when it gets its number.
                let Some(met) = met.get_mut(at).filter(|met| **met) else { continue };
                *met = false;
                if let Some(number) = loops.get_mut(at) {
                    *number = start;
                }
                todo.extend(self.from.get(at).into_iter().flatten().filter(counts).map(|(from, _)| *from));
            }
        }
        loops
    }
}

/// Note that element `n` is met. Is this the first time?
fn meet(met: &mut [bool], n: usize) -> bool {
    met.get_mut(n).is_some_and(|met| !std::mem::replace(met, true))
}

impl Search {
    fn is_new(&self, n: usize) -> bool {
        self.states.get(n) == Some(&State::New)
    }

    fn set(&mut self, n: usize, state: State) {
        if let Some(old) = self.states.get_mut(n) {
            *old = state;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `<use>`s to cut among `count` elements, searched from the first one. `holds` lists the elements that
    /// hold others, and `shows` the `<use>`s with what they show.
    fn cut(count: usize, holds: &[(usize, usize)], shows: &[(usize, usize)]) -> Vec<usize> {
        let mut graph = Graph::new(count, MAX_LINKS);
        for (from, to) in holds {
            graph.lead(*from, *to, Way::Holds);
        }
        for (from, to) in shows {
            graph.lead(*from, *to, Way::Shows);
        }
        let mut cut: Vec<usize> = graph.leading_back(&[0], MAX_STEPS).unwrap().into_iter().collect();
        cut.sort_unstable();
        cut
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn links_past_one_chunk_need_free_memory() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let most = |count: u64, free: u64| with_free(Some(free), None, || chunks::with_at_least(count, || chunks::reading("<svg/>", most_links)));
        assert_eq!([most(1, 0), most(1, u64::MAX)], [MAX_LINKS; 2]);
        assert_eq!([most(2, 0), most(2, u64::MAX)], [MAX_LINKS, 2 * MAX_LINKS]);
        let some_more = MAX_LINKS + 1000;
        assert_eq!(most(2, SPARE_MEMORY + some_more as u64 * LINK_BYTES), some_more);
    }

    /// Lists that hold one link each take the most memory for it.
    #[test]
    fn a_link_takes_no_more_than_is_counted_for_it() {
        let count = 1000;
        let mut graph = Graph::new(2 * count, count);
        for n in 0..count {
            graph.lead(n, count + n, Way::Holds);
        }
        // With what the allocator keeps for each list.
        let bytes = |links: &[Vec<(usize, Option<usize>)>]| -> usize {
            links.iter().filter(|l| !l.is_empty()).map(|l| l.capacity() * size_of::<(usize, Option<usize>)>() + 2 * size_of::<usize>()).sum()
        };
        // The graph, the one without the links cut, the one with its markers and the one that is searched.
        let most = 4 * (bytes(&graph.to) + bytes(&graph.from));
        assert!(most as u64 <= count as u64 * LINK_BYTES, "{most}");
    }

    #[test]
    fn only_the_links_that_lead_back_are_cut() {
        // 0 holds the `<use>`s 1 and 2 of 3, which holds the `<use>` 4 of 0.
        let holds = [(0, 1), (0, 2), (3, 4)];
        assert_eq!(cut(5, &holds, &[(1, 3), (2, 3), (4, 0)]), [4]);
        // Without the last link nothing leads back.
        assert!(cut(5, &holds, &[(1, 3), (2, 3)]).is_empty());
        // A `<use>` of itself.
        assert_eq!(cut(1, &[], &[(0, 0)]), [0]);
    }

    #[test]
    fn each_link_to_a_group_around_the_first_element_is_cut() {
        // Group 1 holds 0, which holds the `<use>`s 2 and 3 of the group.
        assert_eq!(cut(4, &[(1, 0), (0, 2), (0, 3)], &[(2, 1), (3, 1)]), [2, 3]);
        // The same through 4 and 6, which hold the `<use>`s 5 and 7 of the group.
        let holds = [(1, 0), (0, 2), (0, 3), (4, 5), (6, 7)];
        assert_eq!(cut(8, &holds, &[(2, 4), (3, 6), (5, 1), (7, 1)]), [5, 7]);
    }

    /// Elements that hold or take each other in a loop have no link to cut. A `<use>` that leads back to them
    /// has one, whichever of them it shows.
    #[test]
    fn a_loop_without_a_use_counts_as_one_element() {
        let ring = [(0, 1), (1, 0), (1, 2)];
        assert!(cut(3, &ring, &[]).is_empty());
        for shown in [0, 1] {
            assert_eq!(cut(3, &ring, &[(2, shown)]), [2], "{shown}");
        }
    }

    /// Shape 0 takes marker 1, which holds the `<use>` 2 of the shape or of what element 3 holds. A loop through
    /// the marker alone is left, and one through element 3 is cut when that is a pattern.
    #[test]
    fn a_loop_through_a_marker_is_cut_with_a_pattern_in_it() {
        for (name, shown, expected) in [("pattern", 0, vec![]), ("g", 3, vec![]), ("pattern", 3, vec![2])] {
            let mut graph = Graph::new(4, MAX_LINKS);
            graph.name(3, name);
            graph.lead(0, 1, Way::Marker);
            graph.lead(1, 2, Way::Holds);
            graph.lead(2, shown, Way::Shows);
            graph.lead(3, 0, Way::Holds);
            let cut: Vec<usize> = graph.leading_back(&[0], MAX_STEPS).unwrap().into_iter().collect();
            assert_eq!(cut, expected, "{name} {shown}");
        }
    }

    /// Shape 0 takes marker 1 and pattern 3, which hold the `<use>`s 2 and 4 of the shape. With the one in the
    /// pattern cut, only the loop through the marker is left.
    #[test]
    fn a_loop_through_a_marker_beside_one_through_a_pattern_is_left() {
        let mut graph = Graph::new(5, MAX_LINKS);
        graph.name(3, "pattern");
        graph.lead(0, 1, Way::Marker);
        for (from, to) in [(1, 2), (0, 3), (3, 4)] {
            graph.lead(from, to, Way::Holds);
        }
        graph.lead(2, 0, Way::Shows);
        graph.lead(4, 0, Way::Shows);
        assert_eq!(graph.leading_back(&[0], MAX_STEPS), Some(HashSet::from([4])));
    }

    /// Shape 5 takes marker 6, which holds the `<use>` 7 of element 3. That holds the `<use>` 4 of element 0,
    /// which holds the `<use>` 1 of 3. The loop is entered at 3, where the marker leads.
    #[test]
    fn a_marker_leads_to_a_loop_it_is_not_in() {
        let mut graph = Graph::new(8, MAX_LINKS);
        graph.lead(5, 6, Way::Marker);
        for (from, to) in [(0, 1), (3, 4), (6, 7)] {
            graph.lead(from, to, Way::Holds);
        }
        for (from, to) in [(1, 3), (4, 0), (7, 3)] {
            graph.lead(from, to, Way::Shows);
        }
        assert_eq!(graph.leading_back(&[5], MAX_STEPS), Some(HashSet::from([1])));
    }

    /// Each of 100 elements holds the next one, and all but the last two show the last one, which shows the
    /// first. A link to the last one is followed before the next element is met.
    #[test]
    fn the_steps_up_have_a_limit() {
        let mut graph = Graph::new(100, MAX_LINKS);
        for n in 0..98 {
            graph.lead(n, 99, Way::Shows);
        }
        for n in 0..99 {
            graph.lead(n, n + 1, Way::Holds);
        }
        graph.lead(99, 0, Way::Shows);
        assert_eq!(graph.leading_back(&[0], MAX_STEPS), Some(HashSet::from([99])));
        assert_eq!(graph.leading_back(&[0], 1_000), None);
    }

    #[test]
    fn a_graph_with_too_many_links_is_not_searched() {
        for (most, cut) in [(2, Some(HashSet::from([1]))), (1, None)] {
            let mut graph = Graph::new(2, most);
            graph.lead(0, 1, Way::Holds);
            graph.lead(1, 0, Way::Shows);
            assert_eq!(graph.leading_back(&[0], MAX_STEPS), cut, "{most}");
        }
    }
}
