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

use std::collections::HashMap;

use usvg::roxmltree;

use super::values::long;
use super::{BREAKABLE, FILTER, Measure, PAINTS, Reader, SERVERS, Shows, XNode, circles, is_part, link_of, spans, svg_name, tref_id, urls};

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
    for (image, times) in held.elements.iter().zip(&held.times).filter(|(n, _)| svg_name(**n) == Some("feImage")) {
        if let Some(shown) = reader.shown_by(*image) {
            bytes = bytes.saturating_add(reader.filter_bytes(shown).saturating_mul(*times));
        }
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

/// The elements that each element names by one property.
struct Names {
    /// The value of each element, by index into `values`.
    of: Vec<Option<usize>>,
    values: Vec<Value>,
}

/// A value of the property that names elements, by index.
struct Value {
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
        // What each element gives those it holds, for `inherit`: its value, or a paint around it.
        let mut given: Vec<Option<usize>> = vec![None; held.elements.len()];
        let mut of = given.clone();
        // Each after those that hold it.
        for at in held.order.iter().copied() {
            let Some(own) = held.elements.get(at).map(|n| reader.own(*n)[prop]) else { continue };
            let ids = own.value.map(|value| urls(prop, value)).unwrap_or_default();
            let names: Vec<usize> = ids.into_iter().filter_map(|id| reader.ids.get(id)).filter_map(|n| held.at(*n)).collect();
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
                    values.push(Value { names, around, looks, most });
                    Some(values.len() - 1)
                }
            };
            if let (Some(given), Some(of)) = (given.get_mut(at), of.get_mut(at)) {
                (*given, *of) = (value, value.filter(|_| !passes));
            }
        }
        Names { of, values }
    }

    /// At most how many links lead back to where they are from: those between elements that lead to
    /// each other. usvg finds only those in one of the `resources`, or in an element something names:
    /// the other copies of an element, such as those drawn, don't count.
    fn leading_back(&self, held: &Held, resources: &[usize]) -> u64 {
        // The values follow the elements.
        let first = held.to.len();
        let elements = held.to.iter().zip(&self.of).map(|(to, value)| to.iter().copied().chain(value.map(|value| first + value)).collect());
        let values = self.values.iter().map(|value| value.names.iter().copied().chain(value.around.iter().map(|value| first + value)).collect());
        let to: Vec<Vec<usize>> = elements.chain(values).collect();
        let mut group_of = vec![usize::MAX; to.len()];
        for (group, all) in circles(&to, &reversed(&to)).iter().enumerate() {
            for at in all {
                if let Some(of) = group_of.get_mut(*at) {
                    *of = group;
                }
            }
        }
        let mut searched = vec![false; held.to.len()];
        for at in resources.iter().chain(self.values.iter().flat_map(|value| &value.names)) {
            if let Some(searched) = searched.get_mut(*at) {
                *searched = true;
            }
        }
        let times = held.times_in(&searched);
        let links = self.of.iter().zip(&times).enumerate().filter_map(|(at, (value, times))| Some((at, (*value)?, times)));
        let back = links.filter(|(at, value, _)| group_of.get(*at) == group_of.get(first + value));
        back.fold(0u64, |sum, (_, value, times)| {
            let names = self.values.get(value).map_or(1, |value| value.most);
            sum.saturating_add(times.saturating_mul(names))
        })
    }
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
    /// The elements inside each, and what a `<use>` shows.
    pub(super) to: Vec<Vec<usize>>,
    /// Each element before those it holds.
    pub(super) order: Vec<usize>,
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
        Held { elements, index, to, order, sizes, times }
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
