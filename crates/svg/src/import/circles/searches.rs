//! The elements usvg looks at while it searches an SVG for resources that use themselves.
//!
//! Before it converts anything, usvg 0.48.1 (`parser/svgtree/parse.rs`) goes through every pattern,
//! clip path, mask and filter, drawn or not. For each element in one that names another element by
//! the property of that resource, it goes through all of the named element too. When it finds a
//! link that leads back, it drops the link and starts again, from the first element of the SVG. The
//! copies `<use>`s show are gone through like any other element. It also reads the `filter` of the
//! element each `feImage` shows, drawn or not.
//!
//! For each `<tref>` it goes through the SVG from its start to the element the `<tref>` names, and
//! through all of that element for its text (`parser/svgtree/text.rs`). For each `<use>` it goes
//! through all that the element shown holds, also what it makes nothing of, and reads the link of
//! each `<use>` in it.
//!
//! A link names the last element with its id. In a copy a `<use>` shows, only the spans of a text keep
//! their ids. A paint leads back to a pattern when it names the id of the pattern, also when another
//! element with that id is the last one.

use std::collections::{HashMap, HashSet};

use usvg::roxmltree;

use super::values::long;
use super::{
    BREAKABLE, FILTER, Measure, PAINTS, Reader, SERVERS, Shows, XNode, circles, id_of, is_part, link_of, shown_id, spans, svg_name, tref_id, urls,
};

/// How many elements looked at in a search count as one element read: usvg only looks for one
/// attribute of each.
pub(super) const LOOKS: u64 = 16;

/// How many bytes of a value read count as one element read.
pub(super) const READ_BYTES: u64 = 32;

/// What the searches in the elements `held` count as in elements read. The elements are looked at a
/// fixed number of times each here.
pub(super) fn count<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, held: &Held<'a, 'i>) -> u64 {
    let mut all = 0u64;
    for prop in BREAKABLE.into_iter().chain([FILTER]) {
        let is_resource = |n: XNode| svg_name(n) == SERVERS.get(prop).copied();
        let resources: Vec<usize> = held.elements.iter().enumerate().filter(|(_, n)| is_resource(**n)).map(|(at, _)| at).collect();
        if resources.is_empty() {
            continue;
        }
        let names = Names::new(reader, held, prop);
        // The elements gone through for what each element, and all it holds, name.
        let mut named = vec![0u64; held.elements.len()];
        for at in held.order.iter().rev().copied() {
            let own = names.of.get(at).copied().flatten().and_then(|value| names.values.get(value)).map_or(0, |value| value.looks);
            let inside = held.to.get(at).into_iter().flatten().filter_map(|to| named.get(*to));
            let sum = inside.fold(own, |sum, n| sum.saturating_add(*n));
            if let Some(n) = named.get_mut(at) {
                *n = sum;
            }
        }
        // Each search goes through all the SVG for the resources.
        let mut looks = held.sizes.first().copied().unwrap_or(0);
        for at in &resources {
            if let (Some(times), Some(size), Some(named)) = (held.times.get(*at), held.sizes.get(*at), named.get(*at)) {
                looks = looks.saturating_add(times.saturating_mul(size.saturating_add(*named)));
            }
        }
        // Only a search that goes past the resources themselves can find a link that leads back.
        if resources.iter().any(|at| named.get(*at).is_some_and(|n| *n > 0)) {
            looks = looks.saturating_mul(names.leading_back(held, &resources).saturating_add(1));
        }
        all = all.saturating_add(looks);
    }
    let mut bytes = 0u64;
    let links = links_before(held);
    for (at, (n, times)) in held.elements.iter().zip(&held.times).enumerate() {
        let looks = match svg_name(*n) {
            Some("tref") => text_looks(reader, *n),
            // It stops at the link of one that leads back, before it goes through anything.
            Some("use") if held.read.get(at) == Some(&As::Alone) => 0,
            // What usvg makes of the element shown is counted as made.
            Some("use") => reader.measure.target(*n).filter(|shown| shown != n && svg_name(*shown).is_some()).map_or(0, |shown| {
                let (first, count) = (shown.id().get_usize(), shown.descendants().len());
                // It reads the link of each `<use>` inside too, but not of the element itself.
                let [before, after] = [first + 1, first + count].map(|at| links.get(at).copied().unwrap_or(0));
                bytes = bytes.saturating_add(after.saturating_sub(before).saturating_mul(*times));
                let made = held.to.get(at).and_then(|to| to.first()).and_then(|shown| held.sizes.get(*shown)).copied().unwrap_or(0);
                (count as u64).saturating_sub(made)
            }),
            _ => 0,
        };
        all = all.saturating_add(looks.saturating_mul(*times));
    }
    // usvg reads the whole `filter` of what each `feImage` shows, to see whether it names the filter
    // the `feImage` is in.
    let images: Vec<_> = held.elements.iter().zip(&held.times).filter(|(n, _)| svg_name(**n) == Some("feImage")).collect();
    let filters = if images.is_empty() { vec![] } else { filter_bytes(reader, held) };
    for (image, times) in images {
        let shown = shown_id(*image).and_then(|id| held.ids.get(id)).and_then(|at| filters.get(*at));
        bytes = bytes.saturating_add(shown.copied().unwrap_or(0).saturating_mul(*times));
    }
    (all / LOOKS).saturating_add(bytes / READ_BYTES)
}

/// The bytes of the long links of the `<use>`s before each node of the SVG, and before its end.
fn links_before(held: &Held) -> Vec<u64> {
    let Some(root) = held.elements.first() else { return vec![] };
    let mut links = vec![0u64];
    let mut sum = 0u64;
    for n in root.document().descendants() {
        if svg_name(n) == Some("use") {
            sum = sum.saturating_add(link_of(n).map_or(0, long));
        }
        links.push(sum);
    }
    links
}

/// The nodes usvg goes through for `<tref>` `n`: those of the SVG up to the element it names, or all when
/// it names none, and those in that element.
fn text_looks(reader: &Reader, n: XNode) -> u64 {
    let Some(id) = tref_id(n) else { return 0 };
    let nodes = match reader.texts.get(id) {
        // The nodes are numbered as they stand in the SVG.
        Some(named) => named.id().get_usize() + 1 + named.descendants().len(),
        None => n.document().root().descendants().len(),
    };
    nodes as u64
}

/// The bytes of the `filter` that each of the elements `held` may have as its own: with `inherit`, usvg
/// copies the value of what holds it, of which the longest counts.
fn filter_bytes<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, held: &Held<'a, 'i>) -> Vec<u64> {
    let holders = reversed(&held.to);
    let mut bytes = vec![0u64; held.elements.len()];
    // Each after those that hold it.
    for at in held.order.iter().copied() {
        let Some(own) = held.elements.get(at).map(|n| reader.own(*n)[FILTER]) else { continue };
        let around = holders.get(at).filter(|_| own.inherits).into_iter().flatten().filter_map(|holder| bytes.get(*holder));
        let all = around.copied().max().unwrap_or(0).saturating_add(own.value.map_or(0, |value| value.len() as u64));
        if let Some(n) = bytes.get_mut(at) {
            *n = all;
        }
    }
    bytes
}

/// The elements that each element names by one property.
struct Names {
    /// The value of each element, by index into `values`.
    of: Vec<Option<usize>>,
    /// What each element gives those it holds, for `inherit`: its value, or a paint around it.
    given: Vec<Option<usize>>,
    /// Each after those around it.
    values: Vec<Value>,
}

/// A value of the property that names elements, by index.
struct Value {
    /// The element that gives it.
    of: usize,
    names: Vec<usize>,
    /// The patterns with the ids a paint names, as indexes into [`Held::patterns`].
    patterns: Vec<usize>,
    /// The values around it, which count too when `inherit` may stand for them: one for each element
    /// that holds the one with the value, a `<use>` that shows it included.
    around: Vec<usize>,
    /// The elements gone through for the one that is the largest.
    looks: u64,
    /// How many elements the one that names the most of them names.
    most: u64,
}

impl Names {
    fn new<'a, 'i>(reader: &mut Reader<'a, 'i, '_>, held: &Held<'a, 'i>, prop: usize) -> Names {
        let mut values: Vec<Value> = vec![];
        let holders = reversed(&held.to);
        let mut given: Vec<Option<usize>> = vec![None; held.elements.len()];
        let mut of = given.clone();
        // Each after those that hold it.
        for at in held.order.iter().copied() {
            let Some(own) = held.elements.get(at).map(|n| reader.own(*n)[prop]) else { continue };
            let ids = own.value.map(|value| urls(prop, value)).unwrap_or_default();
            let names: Vec<usize> = ids.iter().filter_map(|id| held.ids.get(id)).copied().collect();
            let patterns: Vec<usize> = ids.iter().filter(|_| prop < PAINTS).filter_map(|id| held.patterns_at.get(id)).copied().collect();
            let passes = prop < PAINTS && own.value.is_none() && !own.inherits;
            let mut around: Vec<usize> = vec![];
            if own.inherits || passes {
                around.extend(holders.get(at).into_iter().flatten().filter_map(|holder| given.get(*holder).copied().flatten()));
                around.sort_unstable();
                around.dedup();
            }
            let value = match around[..] {
                [] if names.is_empty() => None,
                [one] if names.is_empty() => Some(one),
                _ => {
                    let looks = names.iter().filter_map(|to| held.sizes.get(*to)).fold(0, |sum: u64, n| sum.saturating_add(*n));
                    let of_all = |by: fn(&Value) -> u64, own: u64| around.iter().filter_map(|at| values.get(*at)).map(by).fold(own, u64::max);
                    let (looks, most) = (of_all(|value| value.looks, looks), of_all(|value| value.most, names.len() as u64));
                    values.push(Value { of: at, names, patterns, around, looks, most });
                    Some(values.len() - 1)
                }
            };
            if let (Some(given), Some(of)) = (given.get_mut(at), of.get_mut(at)) {
                (*given, *of) = (value, value.filter(|_| !passes));
            }
        }
        Names { of, given, values }
    }

    /// At most how many links lead back to where they are from. usvg finds only those in one of the
    /// `resources`, or in an element something names: the other copies of an element, such as those
    /// drawn, don't count.
    fn leading_back(&self, held: &Held, resources: &[usize]) -> u64 {
        let mut searched = vec![false; held.to.len()];
        for at in resources.iter().chain(self.values.iter().flat_map(|value| &value.names)) {
            if let Some(searched) = searched.get_mut(*at) {
                *searched = true;
            }
        }
        // The elements and values that lead to each other by any copy. The values follow the elements,
        // and then the patterns of each id.
        let (first, taken) = (held.to.len(), held.to.len() + self.values.len());
        let named = |value: &Value, patterns: usize| -> Vec<usize> {
            value.names.iter().copied().chain(value.patterns.iter().map(|at| patterns + at)).collect()
        };
        let mut to = held.to.clone();
        for (to, value) in to.iter_mut().zip(&self.of) {
            to.extend(value.map(|value| first + value));
        }
        to.extend(self.values.iter().map(|value| {
            let mut to = named(value, taken);
            to.extend(value.around.iter().map(|value| first + value));
            to
        }));
        to.extend(held.patterns.iter().cloned());
        let by_any = groups(&to);
        // Of those, a copy takes a value only from what holds that copy, so a link leads back when what
        // it names leads to the element that gives the value, or to one with the value that something
        // names: not when it leads to another copy only. Here what each value names follows the
        // elements, then each value as one taken from around, and then the patterns of each id.
        let mut to = held.to.clone();
        for ((to, given), searched) in to.iter_mut().zip(&self.given).zip(&searched) {
            to.extend(given.filter(|_| *searched).map(|value| taken + value));
        }
        for (at, value) in self.values.iter().enumerate() {
            if let Some(to) = to.get_mut(value.of) {
                to.push(first + at);
            }
        }
        to.extend(self.values.iter().map(|value| named(value, taken + self.values.len())));
        to.extend(self.values.iter().enumerate().map(|(at, value)| value.around.iter().map(|value| taken + value).chain([first + at]).collect()));
        to.extend(held.patterns.iter().cloned());
        let group_of = groups(&to);
        // Whether each value leads back, or one around it does: those come before it.
        let mut leads: Vec<bool> = vec![];
        for (at, value) in self.values.iter().enumerate() {
            let group = group_of.get(first + at);
            let own = group == group_of.get(value.of) || group == group_of.get(taken + at);
            leads.push(own || value.around.iter().any(|at| leads.get(*at) == Some(&true)));
        }
        let times = held.times_in(&searched);
        let links = self.of.iter().zip(&times).enumerate().filter_map(|(at, (value, times))| Some((at, (*value)?, times)));
        let back = links.filter(|(at, value, _)| leads.get(*value) == Some(&true) && by_any.get(*at) == by_any.get(first + value));
        back.fold(0u64, |sum, (_, value, times)| {
            let names = self.values.get(value).map_or(1, |value| value.most);
            sum.saturating_add(times.saturating_mul(names))
        })
    }
}

/// The group of each in `to`, by index: those that lead to each other are in the same one.
fn groups(to: &[Vec<usize>]) -> Vec<usize> {
    let mut group_of = vec![usize::MAX; to.len()];
    for (group, all) in circles(to, &reversed(to)).iter().enumerate() {
        for at in all {
            if let Some(of) = group_of.get_mut(*at) {
                *of = group;
            }
        }
    }
    group_of
}

/// What leads to each in `to`, which holds what each leads to.
fn reversed(to: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut back = vec![vec![]; to.len()];
    for (at, list) in to.iter().enumerate() {
        for next in list {
            if let Some(back) = back.get_mut(*next) {
                back.push(at);
            }
        }
    }
    back
}

/// How usvg reads an element.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum As {
    /// With all it holds.
    Whole,
    /// Inside a text, with its spans only.
    Span,
    /// As the `<use>` another `<use>` shows, whose own link leads back to that one: with nothing in it.
    Alone,
}

/// The elements usvg makes something of, and what each holds, by index.
pub(super) struct Held<'a, 'i> {
    /// The root first, also those `<use>`s copy from where usvg reads nothing else.
    pub(super) elements: Vec<XNode<'a, 'i>>,
    /// How usvg reads each.
    read: Vec<As>,
    index: HashMap<(roxmltree::NodeId, As), usize>,
    /// The element a link to each id names: the last one usvg makes with it.
    ids: HashMap<&'a str, usize>,
    /// The patterns of each id, in the order of `patterns_at`.
    patterns: Vec<Vec<usize>>,
    /// Where in `patterns` those of an id are.
    patterns_at: HashMap<&'a str, usize>,
    /// The elements inside each, and what a `<use>` shows.
    pub(super) to: Vec<Vec<usize>>,
    /// Each element before those it holds.
    pub(super) order: Vec<usize>,
    /// The elements usvg makes of each and all it holds.
    sizes: Vec<u64>,
    /// How many times usvg makes each.
    pub(super) times: Vec<u64>,
}

impl<'a, 'i> Held<'a, 'i> {
    /// Of `root` and what it holds.
    pub(super) fn new(measure: &Measure<'a, 'i>, root: XNode<'a, 'i>) -> Self {
        let (mut elements, mut index, mut to, mut sizes) = (vec![], HashMap::new(), vec![], vec![]);
        // How usvg reads each.
        let mut read = vec![];
        // With what holds each. The last of what an element holds is read first.
        let mut stack = vec![(root, None, As::Whole)];
        while let Some((n, holder, how)) = stack.pop() {
            let known = index.get(&(n.id(), how)).copied();
            let at = known.unwrap_or(elements.len());
            if let Some(list) = holder.and_then(|holder: usize| to.get_mut(holder)) {
                let list: &mut Vec<usize> = list;
                list.push(at);
            }
            if known.is_some() {
                continue;
            }
            index.insert((n.id(), how), at);
            elements.push(n);
            read.push(how);
            to.push(vec![]);
            // Each run of text is an element too.
            let name = svg_name(n);
            let runs = if matches!(name, Some("text" | "tspan" | "textPath")) { n.children().filter(|c| c.is_text()).count() } else { 0 };
            sizes.push(1 + runs as u64);
            if name == Some("use") {
                match measure.shows(n) {
                    Shows::Bare(shown) if how != As::Alone => stack.push((shown, Some(at), As::Alone)),
                    Shows::All(shown) if how != As::Alone => stack.push((shown, Some(at), As::Whole)),
                    _ => {}
                }
            } else if how == As::Span || name == Some("text") {
                stack.extend(spans(n).map(|c| (c, Some(at), As::Span)));
            } else {
                stack.extend(n.children().filter(is_part).map(|c| (c, Some(at), As::Whole)));
            }
        }
        let order: Vec<usize> = circles(&to, &reversed(&to)).into_iter().flatten().collect();
        let mut times = vec![0u64; elements.len()];
        if let Some(root) = times.first_mut() {
            *root = 1;
        }
        for at in &order {
            let n = times.get(*at).copied().unwrap_or(0);
            for inside in to.get(*at).into_iter().flatten() {
                if let Some(sum) = times.get_mut(*inside) {
                    *sum = sum.saturating_add(n);
                }
            }
        }
        for at in order.iter().rev() {
            let inside = to.get(*at).into_iter().flatten().filter_map(|to| sizes.get(*to)).fold(0, |sum: u64, n| sum.saturating_add(*n));
            if let Some(size) = sizes.get_mut(*at) {
                *size = size.saturating_add(inside);
            }
        }
        let (mut ids, mut patterns, mut patterns_at) = (HashMap::new(), vec![], HashMap::new());
        // From the last element usvg makes to the first, each after those it holds, with whether it is
        // part of a copy and whether what it holds was gone through. The ids in what was gone through
        // before are all known.
        let mut seen = HashSet::new();
        let mut stack = vec![(0, false, false)];
        while let Some((at, copied, done)) = stack.pop() {
            let (Some(n), Some(how), Some(inside)) = (elements.get(at).copied(), read.get(at), to.get(at)) else { continue };
            if !done {
                if seen.insert((at, copied)) {
                    stack.push((at, copied, true));
                    let copied = copied || svg_name(n) == Some("use");
                    stack.extend(inside.iter().rev().map(|to| (*to, copied, false)));
                }
                continue;
            }
            let Some(id) = id_of(n).filter(|_| !copied || *how == As::Span) else { continue };
            ids.entry(id).or_insert(at);
            if svg_name(n) == Some("pattern") {
                let new = patterns.len();
                let list = *patterns_at.entry(id).or_insert(new);
                if list == new {
                    patterns.push(vec![]);
                }
                patterns.get_mut(list).into_iter().for_each(|list: &mut Vec<usize>| list.push(at));
            }
        }
        Held { elements, read, index, ids, patterns, patterns_at, to, order, sizes, times }
    }

    /// How many times usvg makes each element as one of those `inside`, or in one of them.
    pub(super) fn times_in(&self, inside: &[bool]) -> Vec<u64> {
        let mut all = vec![0u64; self.elements.len()];
        for at in &self.order {
            if inside.get(*at) == Some(&true)
                && let (Some(n), Some(times)) = (all.get_mut(*at), self.times.get(*at))
            {
                *n = *times;
            }
            let n = all.get(*at).copied().unwrap_or(0);
            for to in self.to.get(*at).into_iter().flatten() {
                if let Some(sum) = all.get_mut(*to) {
                    *sum = sum.saturating_add(n);
                }
            }
        }
        all
    }

    /// Is `n` one of the elements?
    pub(super) fn holds(&self, n: XNode) -> bool {
        [As::Whole, As::Span, As::Alone].into_iter().any(|how| self.index.contains_key(&(n.id(), how)))
    }

    /// The element a link to each id names.
    pub(super) fn named(&self) -> HashMap<&'a str, XNode<'a, 'i>> {
        self.ids.iter().filter_map(|(id, at)| Some((*id, *self.elements.get(*at)?))).collect()
    }

    /// The largest product of the factors `by`, one for each element, along elements that hold one
    /// another.
    pub(super) fn largest_product(&self, by: &[f64]) -> f64 {
        let mut products = by.to_vec();
        for at in &self.order {
            let (Some(product), Some(to)) = (products.get(*at).copied(), self.to.get(*at)) else { continue };
            for to in to {
                if let (Some(inside), Some(by)) = (products.get_mut(*to), by.get(*to)) {
                    *inside = inside.max(product * by);
                }
            }
        }
        products.into_iter().fold(1.0, f64::max)
    }
}
