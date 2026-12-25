//! The elements usvg looks at while it searches an SVG for resources that use themselves.
//!
//! Before it converts anything, usvg 0.48.1 (`parser/svgtree/parse.rs`) goes through every pattern,
//! clip path, mask and filter, drawn or not. For each element in one that names another element by
//! the property of that resource, it goes through all of the named element too. When it finds a
//! link that leads back, it drops the link and starts again, from the first element of the SVG. The
//! copies `<use>`s show are gone through like any other element. It also reads the `filter` of the
//! element each `feImage` shows, drawn or not.

use std::collections::{HashMap, HashSet};

use usvg::roxmltree;

use super::{BREAKABLE, FILTER, Measure, PAINTS, Reader, SERVERS, Shows, XNode, circles, is_part, spans, svg_name, urls};

/// How many elements looked at in a search count as one element read: usvg only looks for one
/// attribute of each.
pub(super) const LOOKS: u64 = 16;

/// How many bytes of a `filter` read count as one element read.
const FILTER_BYTES: u64 = 32;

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
    // usvg reads the whole `filter` of what each `feImage` shows, to see whether it names the filter
    // the `feImage` is in.
    let mut bytes = 0u64;
    for (image, times) in held.elements.iter().zip(&held.times).filter(|(n, _)| svg_name(**n) == Some("feImage")) {
        if let Some(shown) = reader.shown_by(*image) {
            bytes = bytes.saturating_add(reader.filter_bytes(shown).saturating_mul(*times));
        }
    }
    (all / LOOKS).saturating_add(bytes / FILTER_BYTES)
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
            let names: Vec<usize> = ids.into_iter().filter_map(|id| reader.ids.get(id)).filter_map(|n| held.at_its_place(*n)).collect();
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
                    values.push(Value { of: at, names, around, looks, most });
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
        // The elements and values that lead to each other by any copy. The values follow the elements.
        let (first, taken) = (held.to.len(), held.to.len() + self.values.len());
        let mut to = held.to.clone();
        for (to, value) in to.iter_mut().zip(&self.of) {
            to.extend(value.map(|value| first + value));
        }
        to.extend(self.values.iter().map(|value| value.names.iter().copied().chain(value.around.iter().map(|value| first + value)).collect()));
        let by_any = groups(&to);
        // Of those, a copy takes a value only from what holds that copy, so a link leads back when what
        // it names leads to the element that gives the value, or to one with the value that something
        // names: not when it leads to another copy only. Here what each value names follows the
        // elements, and then each value as one taken from around.
        let mut to = held.to.clone();
        for ((to, given), searched) in to.iter_mut().zip(&self.given).zip(&searched) {
            to.extend(given.filter(|_| *searched).map(|value| taken + value));
        }
        for (at, value) in self.values.iter().enumerate() {
            if let Some(to) = to.get_mut(value.of) {
                to.push(first + at);
            }
        }
        to.extend(self.values.iter().map(|value| value.names.clone()));
        to.extend(self.values.iter().enumerate().map(|(at, value)| value.around.iter().map(|value| taken + value).chain([first + at]).collect()));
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

/// The elements usvg makes something of, and what each holds, by index.
pub(super) struct Held<'a, 'i> {
    /// The root first, also those `<use>`s copy from where usvg reads nothing else.
    pub(super) elements: Vec<XNode<'a, 'i>>,
    /// By whether it is inside a text, where usvg reads only its spans.
    index: HashMap<(roxmltree::NodeId, bool), usize>,
    /// Those inside a text where they stand.
    in_texts: HashSet<roxmltree::NodeId>,
    /// The elements inside each, and what a `<use>` shows.
    to: Vec<Vec<usize>>,
    /// Each element before those it holds.
    order: Vec<usize>,
    /// The elements usvg makes of each and all it holds.
    sizes: Vec<u64>,
    /// How many times usvg makes each.
    times: Vec<u64>,
}

impl<'a, 'i> Held<'a, 'i> {
    /// Of `root` and what it holds.
    pub(super) fn new(measure: &Measure<'a, 'i>, root: XNode<'a, 'i>) -> Self {
        let (mut elements, mut index, mut to, mut sizes) = (vec![], HashMap::new(), vec![], vec![]);
        // With what holds each, and whether it is inside a text.
        let mut stack = vec![(root, None, false)];
        while let Some((n, holder, in_text)) = stack.pop() {
            let known = index.get(&(n.id(), in_text)).copied();
            let at = known.unwrap_or(elements.len());
            if let Some(list) = holder.and_then(|holder: usize| to.get_mut(holder)) {
                let list: &mut Vec<usize> = list;
                list.push(at);
            }
            if known.is_some() {
                continue;
            }
            index.insert((n.id(), in_text), at);
            elements.push(n);
            to.push(vec![]);
            // Each run of text is an element too.
            let name = svg_name(n);
            let runs = if matches!(name, Some("text" | "tspan" | "textPath")) { n.children().filter(|c| c.is_text()).count() } else { 0 };
            let mut size = 1 + runs as u64;
            if name == Some("use") {
                match measure.shows(n) {
                    Shows::All(shown) => stack.push((shown, Some(at), false)),
                    Shows::Bare(_) => size = 2,
                    Shows::Nothing => {}
                }
            } else if in_text || name == Some("text") {
                stack.extend(spans(n).map(|c| (c, Some(at), true)));
            } else {
                stack.extend(n.children().filter(is_part).map(|c| (c, Some(at), false)));
            }
            sizes.push(size);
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
        let mut in_texts = HashSet::new();
        // Each after what it is in.
        for n in root.descendants().filter(|n| n.is_element()) {
            if n.parent().is_some_and(|p| in_texts.contains(&p.id()) || svg_name(p) == Some("text")) {
                in_texts.insert(n.id());
            }
        }
        Held { elements, index, in_texts, to, order, sizes, times }
    }

    /// How many times usvg makes each element as one of those `inside`, or in one of them.
    fn times_in(&self, inside: &[bool]) -> Vec<u64> {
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

    /// The index of `n` where it stands, in a text or not: usvg leaves out the id of the copy a `<use>`
    /// shows.
    fn at_its_place(&self, n: XNode) -> Option<usize> {
        self.index.get(&(n.id(), self.in_texts.contains(&n.id()))).copied().or_else(|| self.at(n))
    }

    /// The index of `n`, of the one outside a text when there are two.
    fn at(&self, n: XNode) -> Option<usize> {
        [false, true].into_iter().find_map(|in_text| self.index.get(&(n.id(), in_text))).copied()
    }

    /// Is `n` one of the elements?
    pub(super) fn holds(&self, n: XNode) -> bool {
        self.at(n).is_some()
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
