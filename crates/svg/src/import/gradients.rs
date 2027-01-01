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

use super::budget::{shown_id, svg_name, value};
use super::circles::viewports;
use super::convert::{MIDPOINT, MarkedStop, marked_stops, own_stops, stops_read, stops_with_offsets};
use super::{HashMap, HashSet, XNode, css, roxmltree, server_transform};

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

/// What `own` gives for each gradient or the first one along its links that has a value. A link
/// walk stops at any gradient that `accepts` rejects.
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
        (list(self.base), self.kind, self.base.spread_method() as u8, lengths, transform)
    }
}

/// The list of stops, kind, spread method, lengths and transform of a gradient.
type Look = (usize, &'static str, u8, Option<[u32; 6]>, Option<[u32; 6]>);

/// What can differ among the gradients that usvg makes of one element.
#[derive(Clone, Copy, PartialEq, Eq)]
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
    /// Else the number of their list of colors.
    Colors(usize),
}

/// The colors of the stops of `g` in the tree.
fn drawn_colors(g: &usvg::BaseGradient) -> Vec<[u8; 3]> {
    g.stops().iter().map(|s| [s.color().red, s.color().green, s.color().blue]).collect()
}

/// The colors of the stops that usvg keeps from gradient element `g`.
fn written_colors(g: XNode, styles: &css::Styles) -> Vec<[u8; 3]> {
    stops_read(stops_with_offsets(g), |_| {})
        .into_iter()
        .map(|(_, s)| {
            let own = given(s, "stop-color", styles);
            let color = if own.as_deref() == Some("currentColor") { styles.prop(s, "color") } else { own };
            let c = color.and_then(|c| svgtypes::Color::from_str(&c).ok()).unwrap_or_else(svgtypes::Color::black);
            [c.red, c.green, c.blue]
        })
        .collect()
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
        let mut intern = |colors| {
            let next = numbers.len();
            Stops::Colors(*numbers.entry(colors).or_insert(next))
        };
        for g in &drawn {
            lists.entry(list(g.base)).or_insert_with(|| intern(drawn_colors(g.base)));
        }
        let held = by_id.values().filter(|g| own_stops(**g).next().is_some()).map(|g| {
            let of = Stops::Of(g.id());
            (g.id(), if found.contains(&of) { of } else { intern(written_colors(*g, styles)) })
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

    /// The copies of the elements with the ids `linear`, by address. A copy can be of any element with its
    /// stops and kind. When `linear` has only some of those, what it looks like tells which of the ones
    /// `repeated` it is of: one whose own gradient looks the same, or does but for what differs among the
    /// gradients of that element. Else it is of one that has no gradient with its id in the tree, or whose
    /// gradients differ in both lengths and transform.
    fn copies_of(&self, linear: &HashSet<&str>, repeated: &HashMap<NodeId, Differs>) -> HashSet<usize> {
        let (named, copies): (Vec<&Drawn>, Vec<&Drawn>) = self.drawn.iter().partition(|g| self.by_id.contains_key(g.base.id()));
        let ids: HashSet<&str> = named.iter().map(|g| g.base.id()).collect();
        // Whether `linear` has the elements that `meant` is true for, by their stops and kind.
        let by_stops = |meant: &dyn Fn(&str, NodeId) -> bool| {
            let elements = self.by_id.iter().filter(|(id, g)| meant(id, g.id()));
            agreed(elements.filter_map(|(id, g)| {
                let stops = self.held.get(&self.holders.get(&g.id())?.id())?;
                Some(((*stops, svg_name(*g)?), linear.contains(id)))
            }))
        };
        let of_all = by_stops(&|_, _| true);
        let of_unlike = by_stops(&|id, g| repeated.get(&g).is_some_and(|d| !ids.contains(id) || (d.lengths && d.transform)));
        // Whether it has those whose own gradients have a look, without what `differs`.
        let by_look = |differs: Differs| {
            let same = !differs.lengths && !differs.transform;
            let of = |g: &Drawn| self.by_id.get(g.base.id()).and_then(|e| repeated.get(&e.id()));
            let own = named.iter().filter(|g| of(g).is_some_and(|d| same || *d == differs));
            (differs, agreed(own.map(|g| (g.look(differs), linear.contains(g.base.id())))))
        };
        let looks = [(false, false), (true, false), (false, true)].map(|(lengths, transform)| by_look(Differs { lengths, transform }));
        let is_linear = |g: &&Drawn| {
            let key = self.lists.get(&list(g.base)).map(|stops| (*stops, g.kind));
            let alike = || looks.iter().find_map(|(differs, of_look)| of_look.get(&g.look(*differs)));
            key.and_then(|key| of_all.get(&key).or_else(alike).or_else(|| of_unlike.get(&key))) == Some(&true)
        };
        copies.into_iter().filter(is_linear).map(|g| address(g.base)).collect()
    }

    /// What `marked` has for the elements whose stops each list of the tree holds, by its address.
    fn midpoints(&self, marked: &HashMap<NodeId, Vec<MarkedStop>>) -> HashMap<usize, Vec<MarkedStop>> {
        let given = agreed(self.held.iter().map(|(g, stops)| (*stops, marked.get(g))));
        self.lists.iter().filter_map(|(at, stops)| Some((*at, (*given.get(stops)?)?.clone()))).collect()
    }
}
