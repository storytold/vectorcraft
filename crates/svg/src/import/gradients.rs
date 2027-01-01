//! What usvg's tree doesn't tell about the gradients of an SVG: which of them mix their colors in
//! linear light, and which of their stops stand for moved midpoints.
//!
//! usvg can make several gradients of one element: one for each object that it is fitted to the box of or
//! that takes it by `context-fill` or `context-stroke`, and one for each size of viewport when it depends on
//! the viewport ([`viewports`]). One of them keeps the id of the element. The others, its copies, get ids
//! usvg makes up (`linearGradient2`…), and can have other lengths or another transform. The tree can have
//! copies alone: for a `<use>` whose art takes its paint over, usvg makes the paint of the `<use>` itself
//! first, and that gradient isn't in the tree.
//!
//! All gradients made of one element share one list of stops, and so do those of the elements that link to
//! it for their stops. The address of the list tells which elements a copy can be of.

use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::str::FromStr;
use std::sync::Arc;

use craft_svg::tree::usvg::{self, roxmltree::NodeId};
use svgtypes::LengthUnit;

use super::budget::{shown_id, svg_name, value};
use super::circles::viewports;
use super::convert::{MIDPOINT, MarkedStop, marked_stops, own_stops, stops_read, stops_with_offsets};
use super::{HashMap, HashSet, XNode, css, roxmltree, server_transform};
use crate::export::one_place;

/// What a file says about the gradients in the tree usvg makes of it.
#[derive(Default)]
pub(super) struct Gradients {
    /// The ids of the elements that mix their colors in linear light.
    linear: HashSet<String>,
    /// The copies of those elements, by address in the tree.
    linear_copies: HashSet<usize>,
    /// The lists of stops in which some stand for midpoints, by address in the tree.
    midpoints: HashMap<usize, Vec<MarkedStop>>,
}

impl Gradients {
    /// What `xml` says about the gradients in `tree`, which usvg made of it. The gradients of the SVG
    /// images in it are of other files: `of_image` tells them by the address of their `Arc`.
    pub(super) fn new(xml: &roxmltree::Document, tree: &usvg::Tree, of_image: impl Fn(usize) -> bool) -> Self {
        let text = xml.input_text();
        if !text.contains("linearRGB") && !text.contains(MIDPOINT) {
            return Self::default();
        }
        let gradients = server_transform::elements(xml).into_iter().filter(|n| is_gradient(*n));
        // Of the elements with one id usvg finds the last.
        let by_id: HashMap<&str, XNode> = gradients.filter_map(|g| Some((value(g, "id")?, g))).collect();
        let styles = css::Styles::new(xml);
        let is_linear = |g: XNode| styles.prop(g, "color-interpolation").as_deref() == Some("linearRGB");
        let linear: HashSet<&str> = by_id.iter().filter(|(_, g)| is_linear(**g)).map(|(id, _)| *id).collect();
        let marked: HashMap<NodeId, Vec<MarkedStop>> = by_id.values().filter_map(|g| Some((g.id(), marked_stops(*g)?))).collect();
        if linear.is_empty() && marked.is_empty() {
            return Self::default();
        }
        let matched = Matched::new(by_id, Drawn::all(tree, of_image), &styles);
        Self {
            linear_copies: if linear.is_empty() { HashSet::new() } else { matched.copies_of(&linear, &matched.repeated(text, &styles)) },
            midpoints: matched.midpoints(&marked),
            linear: linear.into_iter().map(str::to_string).collect(),
        }
    }

    /// Does gradient `g` of the tree mix its colors in linear light (`color-interpolation`)?
    pub(super) fn is_linear(&self, g: &usvg::BaseGradient) -> bool {
        self.linear.contains(g.id()) || self.linear_copies.contains(&address(g))
    }

    /// The stops of gradient `g` of the tree as the file has them, when some stand for midpoints.
    pub(super) fn midpoints(&self, g: &usvg::BaseGradient) -> Option<&[MarkedStop]> {
        self.midpoints.get(&list(g)).map(Vec::as_slice)
    }
}

fn address(g: &usvg::BaseGradient) -> usize {
    std::ptr::from_ref(g) as usize
}

/// The address of the list of stops of `g`.
fn list(g: &usvg::BaseGradient) -> usize {
    g.stops().as_ptr() as usize
}

fn is_gradient(n: XNode) -> bool {
    matches!(svg_name(n), Some("linearGradient" | "radialGradient"))
}

/// What `n` itself gives for property `name`, as usvg reads it.
fn given(n: XNode, name: &str, styles: &css::Styles) -> Option<String> {
    styles.declared_in_usvg(n, name).or_else(|| value(n, name).map(str::to_string))
}

/// What `own` gives for each gradient, or else for the first one along its links that it gives something
/// for. The links end at a gradient that `accepts` turns down.
fn along_links<'a, 'i, T: Copy>(
    by_id: &HashMap<&'a str, XNode<'a, 'i>>,
    accepts: impl Fn(XNode<'a, 'i>) -> bool,
    own: impl Fn(XNode<'a, 'i>) -> Option<T>,
) -> HashMap<NodeId, T> {
    let mut known: HashMap<NodeId, Option<T>> = HashMap::new();
    for g in by_id.values() {
        let (mut passed, mut at) = (vec![], Some(*g));
        let found = loop {
            let Some(n) = at.filter(|n| accepts(*n)) else { break None };
            if let Some(known) = known.get(&n.id()) {
                break *known;
            }
            let given = own(n);
            // Nothing until something is found: links in a circle end here.
            known.insert(n.id(), given);
            if given.is_some() {
                break given;
            }
            passed.push(n.id());
            at = shown_id(n).and_then(|id| by_id.get(id)).copied();
        };
        known.extend(passed.into_iter().map(|n| (n, found)));
    }
    known.into_iter().filter_map(|(n, found)| Some((n, found?))).collect()
}

/// What `given` has for each key, where that is the same each time.
fn agreed<K: Eq + Hash, T: PartialEq>(given: impl Iterator<Item = (K, T)>) -> HashMap<K, T> {
    let mut all: HashMap<K, Option<T>> = HashMap::new();
    for (key, value) in given {
        match all.entry(key) {
            Entry::Vacant(e) => {
                e.insert(Some(value));
            }
            Entry::Occupied(mut e) => {
                if e.get().as_ref() != Some(&value) {
                    e.insert(None);
                }
            }
        }
    }
    all.into_iter().filter_map(|(key, value)| Some((key, value?))).collect()
}

/// A gradient in usvg's tree.
struct Drawn<'t> {
    base: &'t usvg::BaseGradient,
    /// The name of the elements it can be of.
    kind: &'static str,
    /// The bits of its lengths.
    lengths: [u32; 6],
}

impl<'t> Drawn<'t> {
    /// Those in `tree`, without the ones of its SVG images ([`Gradients::new`]).
    fn all(tree: &'t usvg::Tree, of_image: impl Fn(usize) -> bool) -> Vec<Self> {
        let linear = tree.linear_gradients().iter().filter(|g| !of_image(Arc::as_ptr(g) as usize));
        let linear = linear.map(|g| Self::new("linearGradient", g, [g.x1(), g.y1(), g.x2(), g.y2(), 0.0, 0.0]));
        let radial = tree.radial_gradients().iter().filter(|g| !of_image(Arc::as_ptr(g) as usize));
        let radial = radial.map(|g| Self::new("radialGradient", g, [g.cx(), g.cy(), g.r().get(), g.fx(), g.fy(), g.fr().get()]));
        linear.chain(radial).collect()
    }

    fn new(kind: &'static str, base: &'t usvg::BaseGradient, lengths: [f32; 6]) -> Self {
        Self { base, kind, lengths: lengths.map(f32::to_bits) }
    }

    /// What it looks like, without what `differs` among the gradients of one element.
    fn look(&self, differs: Differs) -> Look {
        let t = self.base.transform();
        let transform = [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f32::to_bits);
        let (lengths, transform) = ((!differs.lengths).then_some(self.lengths), (!differs.transform).then_some(transform));
        (self.base.spread_method() as u8, lengths, transform)
    }
}

/// The spread method of a gradient, and the bits of its lengths and of its transform: `None` for what can
/// differ among the gradients of one element.
type Look = (u8, Option<[u32; 6]>, Option<[u32; 6]>);

/// What can differ among the gradients that usvg makes of one element.
#[derive(Clone, Copy)]
struct Differs {
    lengths: bool,
    transform: bool,
}

/// What tells the stops of one element from those of another, in the file and in the tree.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Stops {
    /// The element that has them, when the tree has a gradient with the id of an element that they are
    /// the stops of.
    Of(NodeId),
    /// Else a number that all lists with the same [`StopKey`]s have.
    Like(usize),
}

/// The stops of a gradient, and the name of the elements it can be of.
type StopsAndKind<'a> = (Stops, &'a str);

/// The bits of a stop's offset, its color, and the bits of its opacity.
type StopKey = (u32, [u8; 3], u32);

fn stop_key(offset: f32, color: [u8; 3], opacity: usvg::Opacity) -> StopKey {
    (offset.to_bits(), color, opacity.get().to_bits())
}

/// The stops of `g` in the tree.
fn drawn_stops(g: &usvg::BaseGradient) -> Vec<StopKey> {
    g.stops().iter().map(|s| stop_key(s.offset().get(), [s.color().red, s.color().green, s.color().blue], s.opacity())).collect()
}

/// What usvg reads for property `name` of the stop `s`. `inherit` stands for what its parent has, and so does
/// no value at all for `color`.
fn stop_value(s: XNode, name: &str, styles: &css::Styles) -> Option<String> {
    let mut values = s.ancestors().filter(|a| a.is_element()).map(|e| given(e, name, styles));
    values.find(|v| v.as_deref().map_or(name != "color", |v| v != "inherit")).flatten()
}

/// The `stop-opacity` of the stop `s`, a number or a percentage: 1 for anything else.
fn stop_opacity(s: XNode, styles: &css::Styles) -> usvg::Opacity {
    match stop_value(s, "stop-opacity", styles).and_then(|v| v.parse::<svgtypes::Length>().ok()) {
        Some(l) if l.unit == LengthUnit::Percent => usvg::Opacity::new_clamped(l.number as f32 / 100.0),
        Some(l) if l.unit == LengthUnit::None => usvg::Opacity::new_clamped(l.number as f32),
        _ => usvg::Opacity::ONE,
    }
}

/// Moves `stops` apart as usvg does those it keeps: the second of two at 0 goes up a little. Then, of two in
/// one place, the first goes down a little, and a stop before the place of the one ahead of it goes there.
fn shift_offsets<T>(stops: &mut [(f32, T)]) {
    for i in 1..stops.len() {
        if let Some([(before, _), (after, _), ..]) = stops.get_mut(i - 1..)
            && one_place(*before, 0.0)
            && one_place(*after, 0.0)
        {
            *after = *before + f32::EPSILON;
        }
    }
    for i in 1..stops.len() {
        if let Some([(before, _), (after, _), ..]) = stops.get_mut(i - 1..)
            && (*before > *after || one_place(*before, *after))
        {
            *after = *before;
            *before = (*before - f32::EPSILON).max(0.0);
        }
    }
}

/// The stops that usvg keeps of gradient element `g`, with the offsets it gives them.
fn written_stops(g: XNode, styles: &css::Styles) -> Vec<StopKey> {
    let mut read = stops_read(stops_with_offsets(g), |_| {});
    shift_offsets(&mut read);
    let keys = read.into_iter().map(|(offset, s)| {
        let own = stop_value(s, "stop-color", styles);
        let color = if own.as_deref() == Some("currentColor") { stop_value(s, "color", styles) } else { own };
        let c = color.and_then(|c| svgtypes::Color::from_str(&c).ok()).unwrap_or_else(svgtypes::Color::black);
        stop_key(offset, [c.red, c.green, c.blue], usvg::Opacity::new_u8(c.alpha) * stop_opacity(s, styles))
    });
    keys.collect()
}

/// The gradient elements of a file and the gradients of the tree, matched by their stops.
struct Matched<'a, 'i, 't> {
    by_id: HashMap<&'a str, XNode<'a, 'i>>,
    /// The element each one has its stops from: itself, or the first along its links that has any.
    holders: HashMap<NodeId, XNode<'a, 'i>>,
    /// The stops of the elements that have any themselves.
    held: HashMap<NodeId, Stops>,
    drawn: Vec<Drawn<'t>>,
    /// The stops in each list of the tree, by its address.
    lists: HashMap<usize, Stops>,
}

impl<'a, 'i, 't> Matched<'a, 'i, 't> {
    fn new(by_id: HashMap<&'a str, XNode<'a, 'i>>, drawn: Vec<Drawn<'t>>, styles: &css::Styles) -> Self {
        let holders = along_links(&by_id, |_| true, |g| own_stops(g).next().map(|_| g));
        let holder = |g: &Drawn| holders.get(&by_id.get(g.base.id())?.id());
        let mut lists: HashMap<usize, Stops> = drawn.iter().filter_map(|g| Some((list(g.base), Stops::Of(holder(g)?.id())))).collect();
        let found: HashSet<Stops> = lists.values().copied().collect();
        let mut numbers = HashMap::new();
        let mut intern = |stops| {
            let next = numbers.len();
            Stops::Like(*numbers.entry(stops).or_insert(next))
        };
        for g in &drawn {
            lists.entry(list(g.base)).or_insert_with(|| intern(drawn_stops(g.base)));
        }
        let held = by_id.values().filter(|g| own_stops(**g).next().is_some()).map(|g| {
            let of = Stops::Of(g.id());
            (g.id(), if found.contains(&of) { of } else { intern(written_stops(*g, styles)) })
        });
        Self { held: held.collect(), by_id, holders, drawn, lists }
    }

    /// The elements that usvg may make more than one gradient of, each with what can differ among those.
    /// `text` is that of the file.
    fn repeated(&self, text: &str, styles: &css::Styles) -> HashMap<NodeId, Differs> {
        let in_context = ["context-fill", "context-stroke"].iter().any(|paint| text.contains(paint));
        let kinds = ["linearGradient", "radialGradient"].into_iter().filter_map(|kind| Some((kind, viewports::lengths(kind)?.1)));
        let lengths = kinds.flat_map(|(kind, lengths)| lengths.iter().map(move |(name, _)| (*name, Some(kind))));
        let linked: HashMap<&str, HashMap<NodeId, &str>> = lengths
            .chain([("gradientUnits", None)])
            .map(|(name, kind)| (name, along_links(&self.by_id, |g| kind.is_none() || svg_name(g) == kind, |g| value(g, name))))
            .collect();
        let repeats = |g: &XNode| {
            let linked = |name: &str| linked.get(name).and_then(|given| given.get(&g.id())).copied();
            let lengths = viewports::is_stretched(*g, linked) == Some(true);
            let fitted = linked("gradientUnits") != Some("userSpaceOnUse");
            let moves = || given(*g, "transform-origin", styles).is_some_and(|origin| viewports::moves(&origin));
            let transform = in_context || fitted || moves();
            (lengths || transform).then_some((g.id(), Differs { lengths, transform }))
        };
        self.by_id.values().filter_map(repeats).collect()
    }

    /// The copies of the elements with the ids `linear`, by address. What a copy looks like doesn't always
    /// tell which element it is of, so `linear` has to have all those it can be of: the ones with its stops
    /// and kind, or of these only the ones `repeated` whose own gradient, if the tree has one, looks the same
    /// but for what differs among the gradients of that element.
    fn copies_of(&self, linear: &HashSet<&str>, repeated: &HashMap<NodeId, Differs>) -> HashSet<usize> {
        let (named, copies): (Vec<&Drawn>, Vec<&Drawn>) = self.drawn.iter().partition(|g| self.by_id.contains_key(g.base.id()));
        let named: HashMap<&str, &Drawn> = named.into_iter().map(|g| (g.base.id(), g)).collect();
        // Whether `linear` has all the elements with some stops and kind, and all those of them with one look.
        let mut all: HashMap<StopsAndKind, bool> = HashMap::new();
        let mut alike: HashMap<(StopsAndKind, Option<Look>), bool> = HashMap::new();
        for (id, g) in &self.by_id {
            let stops = self.holders.get(&g.id()).and_then(|holder| self.held.get(&holder.id()));
            let Some(key) = stops.copied().zip(svg_name(*g)) else { continue };
            *all.entry(key).or_insert(true) &= linear.contains(id);
            if let Some(differs) = repeated.get(&g.id()) {
                let look = named.get(id).map(|own| own.look(*differs));
                *alike.entry((key, look)).or_insert(true) &= linear.contains(id);
            }
        }
        let is_linear = |g: &&Drawn| {
            let Some(key) = self.lists.get(&list(g.base)).map(|stops| (*stops, g.kind)) else { return false };
            let look = |lengths, transform| Some(g.look(Differs { lengths, transform }));
            let looks = [None, look(true, false), look(false, true), look(true, true)];
            let found: Vec<bool> = looks.into_iter().filter_map(|look| alike.get(&(key, look)).copied()).collect();
            all.get(&key) == Some(&true) || (!found.is_empty() && !found.contains(&false))
        };
        copies.into_iter().filter(is_linear).map(|g| address(g.base)).collect()
    }

    /// What `marked` has for the elements whose stops each list of the tree holds, by its address.
    fn midpoints(&self, marked: &HashMap<NodeId, Vec<MarkedStop>>) -> HashMap<usize, Vec<MarkedStop>> {
        let given = agreed(self.held.iter().map(|(g, stops)| (*stops, marked.get(g))));
        self.lists.iter().filter_map(|(at, stops)| Some((*at, (*given.get(stops)?)?.clone()))).collect()
    }
}
