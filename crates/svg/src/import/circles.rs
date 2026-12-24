//! Circles of patterns, masks, clip paths and filters, found in the XML before usvg runs.
//!
//! usvg converts a pattern, mask, clip path or filter where it is used, with all it holds, by
//! recursion. One that holds something using it again, directly or through others, is converted
//! without end and overflows the stack (an abort, not an error). usvg leaves out links of the
//! shortest circles only: a resource that uses itself, and two of one kind that use each other by
//! the same property. An SVG that draws any other circle is refused here.
//!
//! What counts is what usvg 0.48.1 converts (`parser/converter.rs` and the modules it calls):
//! * a drawn element's `clip-path`, `mask` and `filter`, and the `fill`, `stroke` and markers of
//!   the shapes and text, which may come from outside the pattern, mask or image they are in;
//! * the clip path of a clip path and the mask of a mask;
//! * the content a pattern or filter takes from another one it links to by `href`;
//! * the element a `feImage` shows.
//!
//! In a clip path only the `clip-path` of the shapes, text and `<use>`s directly in it counts. A
//! marker is never drawn inside itself, so a circle of markers ends after each was drawn once; one
//! is refused only when they nest too deep together, with the circles they lead to and the parts
//! between. Art beside the element that uses the next one isn't around it. A pattern, mask, clip path or filter in a circle with markers is converted again for
//! each of them, so such a circle is refused. A circle that nothing drawn leads to is never
//! converted, so an SVG with one is read.
//!
//! An id names the last element that has it, except for a `<use>`, which shows the first
//! (`budget`). Values follow usvg's own cascade: presentation attributes, then the style sheets'
//! rules, then the `style` attribute. Where usvg's choice depends on more than is kept here (an
//! invalid shape or transform, a pattern without a size, a `switch`, `systemLanguage` and the other
//! conditions, `inherit`), every possible link counts. So do three rare links usvg leaves out: a
//! `filter` inside the filter it names, one back to a resource from a resource inside another, and
//! the markers of a shape whose `visibility` hides it.

use std::collections::{HashMap, HashSet};

use usvg::roxmltree;

use super::budget::{Measure, Shows, XLINK_NS, is_part, rule_matches, shown_id, svg_name};
use super::{SVG_NS, XNode};
use crate::MAX_ELEMENT_DEPTH;

/// The properties read of each element, by index.
const PROPS: [&str; 10] = ["fill", "stroke", "marker-start", "marker-mid", "marker-end", "clip-path", "mask", "filter", "display", "text-decoration"];
const STROKE: usize = 1;
const CLIP: usize = 5;
const MASK: usize = 6;
const FILTER: usize = 7;
const DISPLAY: usize = 8;
const DECORATION: usize = 9;

/// The element each property's `url()` has to name, by the property's index.
const SERVERS: [&str; 8] = ["pattern", "pattern", "marker", "marker", "marker", "clipPath", "mask", "filter"];

/// The properties usvg drops links of that make the shortest circles.
const BREAKABLE: [usize; 4] = [0, STROKE, CLIP, MASK];

/// How many of [`PROPS`], from the first, pass to the elements inside.
const INHERITED: usize = 5;
/// How many of those are paints.
const PAINTS: usize = 2;

/// Most times [`Reader::marker_depths`] looks at each link of a circle of markers, on average, while it
/// follows the ways through it, whose number can double with each marker.
const LINK_LOOKS: usize = 256;
/// Most looks in one SVG: each link of one with many links gets fewer, but at least one.
const LOOKS: usize = 200_000;

/// The level of a link that any element in its part may make: counted as the deepest one.
const ANYWHERE: usize = usize::MAX;

/// The value an element gives a property itself.
#[derive(Clone, Copy, Default)]
struct Own<'a> {
    /// Its last value other than `inherit`.
    value: Option<&'a str>,
    important: bool,
    /// `inherit` was given: the value may be the one around it instead of, or besides, `value`.
    inherits: bool,
}

impl<'a> Own<'a> {
    fn give(&mut self, value: &'a str, important: bool) {
        self.inherits |= value == "inherit";
        // An `!important` value is replaced by no later one.
        if !self.important {
            (self.value, self.important) = if value == "inherit" { (None, false) } else { (Some(value), important) };
        }
    }
}

/// Something usvg converts: a resource, or (`shown`) an element with its own properties, as the
/// document's root and what a `feImage` shows are.
#[derive(Clone, Copy)]
struct Part<'a, 'i> {
    node: XNode<'a, 'i>,
    shown: bool,
}

/// That converting one part converts another (indexes into [`Reader::parts`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Link {
    from: usize,
    to: usize,
    /// The index of the property that makes it, when an element inside `from` (or `from` itself)
    /// gives that property itself. usvg looks for the circles it breaks among these.
    own: Option<usize>,
}

/// Where an element being read stands.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Child,
    /// What a `<use>` shows.
    Used,
    /// Inside a `<text>`.
    Text,
}

/// The element that gives an inherited property, and whether it is part of a copy a `<use>` makes:
/// `None` when nothing inside the part gives it.
type Giver<'a, 'i> = Option<(XNode<'a, 'i>, bool)>;

/// An element still to read in a part.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Step<'a, 'i> {
    node: XNode<'a, 'i>,
    place: Place,
    /// What gives each inherited property around it.
    around: [Giver<'a, 'i>; INHERITED],
    /// Whether it is part of a copy a `<use>` makes.
    copied: bool,
    /// How deep it is in the part, from 1.
    depth: usize,
}

struct Reader<'a, 'i, 'm> {
    measure: &'m Measure<'a, 'i>,
    /// The style sheets' rules that give any of [`PROPS`].
    rules: Vec<&'m simplecss::Rule<'a>>,
    /// The last element of each id.
    ids: HashMap<&'a str, XNode<'a, 'i>>,
    /// The ids more than one element has.
    repeated: HashSet<&'a str>,
    own: HashMap<roxmltree::NodeId, [Own<'a>; PROPS.len()]>,
    /// The elements whose `filter` usvg drops: a `feImage` of that filter shows them.
    unfiltered: HashSet<roxmltree::NodeId>,
    parts: Vec<Part<'a, 'i>>,
    /// How deep the elements in each part read are, and the part itself.
    heights: Vec<usize>,
    index: HashMap<(roxmltree::NodeId, bool), usize>,
    /// Each link, with how deep in its part, from 1 for the part itself, the deepest element is that
    /// makes it: [`ANYWHERE`] when that isn't kept.
    links: HashMap<Link, usize>,
    /// Each pattern, clip path or mask read, with one of its kind that some element inside it
    /// names, drawn or not, and the index of the property naming it.
    given: HashSet<(roxmltree::NodeId, roxmltree::NodeId, usize)>,
}

/// Would usvg convert `xml` without end? Without recursion; each element is read once for each
/// part that holds it, and a few times more when the properties given around it differ. `xml` has
/// passed `budget::check`, which bounds the copies `<use>`s make.
pub(super) fn endless(xml: &roxmltree::Document) -> bool {
    let elements = elements(xml.root_element());
    if !elements.iter().any(|n| matches!(svg_name(*n), Some("pattern" | "mask" | "clipPath" | "filter" | "marker"))) {
        return false;
    }
    let (mut ids, mut repeated) = (HashMap::new(), HashSet::new());
    for n in &elements {
        if let Some(id) = id_of(*n)
            && ids.insert(id, *n).is_some()
        {
            repeated.insert(id);
        }
    }
    let measure = Measure::new(xml);
    let gives = |rule: &&simplecss::Rule| rule.declarations.iter().any(|d| d.name == "marker" || PROPS.contains(&d.name));
    let mut reader = Reader {
        rules: measure.rules().iter().filter(gives).collect(),
        measure: &measure,
        ids,
        repeated,
        own: HashMap::new(),
        unfiltered: HashSet::new(),
        parts: vec![],
        heights: vec![],
        index: HashMap::new(),
        links: HashMap::new(),
        given: HashSet::new(),
    };
    for image in elements.into_iter().filter(|n| svg_name(*n) == Some("feImage")) {
        reader.drop_filter(image);
    }
    reader.part(xml.root_element(), true);
    let mut at = 0;
    while let Some(part) = reader.parts.get(at).copied() {
        reader.read(at, part);
        at += 1;
    }
    reader.has_circle()
}

/// `root` and the elements usvg reads inside it, in document order.
fn elements<'a, 'i>(root: XNode<'a, 'i>) -> Vec<XNode<'a, 'i>> {
    let mut found = vec![];
    // With whether each is inside a text.
    let mut stack = vec![(root, false)];
    while let Some((n, in_text)) = stack.pop() {
        found.push(n);
        // usvg reads only spans inside a text, and nothing inside a `<use>`.
        match svg_name(n) {
            Some("use") => {}
            Some("text") => stack.extend(spans(n).rev().map(|c| (c, true))),
            _ if in_text => stack.extend(spans(n).rev().map(|c| (c, true))),
            _ => stack.extend(n.children().rev().filter(is_part).map(|c| (c, false))),
        }
    }
    found
}

/// Does usvg read an attribute in namespace `ns`?
fn read_ns(ns: Option<&str>) -> bool {
    matches!(ns, None | Some(SVG_NS | XLINK_NS | roxmltree::NS_XML_URI))
}

fn id_of<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == "id" && read_ns(a.namespace())).map(|a| a.value()).filter(|id| !id.is_empty())
}

fn is_shape(name: &str) -> bool {
    matches!(name, "circle" | "ellipse" | "line" | "path" | "polygon" | "polyline" | "rect")
}

/// The spans usvg reads directly inside `n`, a text or a span.
fn spans<'a, 'i>(n: XNode<'a, 'i>) -> impl DoubleEndedIterator<Item = XNode<'a, 'i>> {
    let (text, tref) = (svg_name(n) == Some("text"), svg_name(n) == Some("tref"));
    n.children().filter(move |c| match svg_name(*c) {
        Some("a" | "tspan" | "tref") => !tref,
        Some("textPath") => text,
        _ => false,
    })
}

/// Does usvg read what is in an element named `name` standing at `place`, in a clip path when
/// `clip`? `hidden`: its own `display` is `none`.
fn is_drawn(name: &str, place: Place, clip: bool, hidden: bool) -> bool {
    // usvg doesn't look at the `display` of a symbol, and shows the spans inside a hidden one.
    match place {
        Place::Text => matches!(name, "a" | "tspan" | "tref" | "textPath"),
        Place::Used if name == "symbol" => true,
        _ if hidden => false,
        _ if is_shape(name) => true,
        _ => matches!(name, "image" | "text" | "use") || (!clip && matches!(name, "a" | "g" | "svg" | "switch")),
    }
}

/// The ids `value` of the property at index `prop` refers to, as usvg parses it.
fn urls(prop: usize, value: &str) -> Vec<&str> {
    match prop {
        0..=STROKE => match svgtypes::Paint::from_str(value) {
            Ok(svgtypes::Paint::FuncIRI(id, _)) => vec![id],
            _ => vec![],
        },
        FILTER => svgtypes::FilterValueListParser::from(value)
            .map_while(Result::ok)
            .filter_map(|v| match v {
                svgtypes::FilterValue::Url(id) => Some(id),
                _ => None,
            })
            .collect(),
        _ => svgtypes::FuncIRI::from_str(value).map(|iri| iri.0).into_iter().collect(),
    }
}

impl<'a, 'i> Reader<'a, 'i, '_> {
    /// The values `n` gives [`PROPS`] itself.
    fn own(&mut self, n: XNode<'a, 'i>) -> [Own<'a>; PROPS.len()] {
        if let Some(own) = self.own.get(&n.id()) {
            return *own;
        }
        let mut own = [Own::default(); PROPS.len()];
        for a in n.attributes().filter(|a| read_ns(a.namespace())) {
            // The first of two of one name counts.
            for (o, _) in own.iter_mut().zip(PROPS).filter(|(o, name)| *name == a.name() && o.value.is_none() && !o.inherits) {
                o.give(a.value(), false);
            }
        }
        let mut declare = |d: &simplecss::Declaration<'a>| {
            for (o, name) in own.iter_mut().zip(PROPS) {
                if name == d.name || (d.name == "marker" && name.starts_with("marker-")) {
                    o.give(d.value, d.important);
                }
            }
        };
        for rule in &self.rules {
            if rule_matches(rule, n) {
                rule.declarations.iter().for_each(&mut declare);
            }
        }
        if let Some(style) = n.attribute("style") {
            simplecss::DeclarationTokenizer::from(style).for_each(|d| declare(&d));
        }
        self.own.insert(n.id(), own);
        own
    }

    /// Notes the element `feImage` `image` shows when its `filter` is the one `image` is in: usvg
    /// drops that `filter`.
    fn drop_filter(&mut self, image: XNode<'a, 'i>) {
        let Some(filter) = image.parent_element().and_then(id_of) else { return };
        let Some(shown) = shown_id(image).and_then(|id| self.ids.get(id)).copied() else { return };
        let own = self.own(shown)[FILTER];
        if !own.inherits && own.value.is_some_and(|v| urls(FILTER, v).contains(&filter)) {
            self.unfiltered.insert(shown.id());
        }
    }

    /// The index of a part, added to those still to read when it is new.
    fn part(&mut self, node: XNode<'a, 'i>, shown: bool) -> usize {
        let new = self.parts.len();
        let at = *self.index.entry((node.id(), shown)).or_insert(new);
        if at == new {
            self.parts.push(Part { node, shown });
        }
        at
    }

    /// The resources `value` of the property at index `prop` names.
    fn named(&self, prop: usize, value: &str) -> Vec<XNode<'a, 'i>> {
        urls(prop, value).into_iter().filter_map(|id| self.ids.get(id).copied()).filter(|t| svg_name(*t) == SERVERS.get(prop).copied()).collect()
    }

    /// Adds link `l`, which an element at `level` in its part makes ([`Reader::links`]).
    fn add(&mut self, l: Link, level: usize) {
        let deepest = self.links.entry(l).or_default();
        *deepest = level.max(*deepest);
    }

    /// Links part `from`, by an element at `level` in it, to what `value` of the property at index
    /// `prop` names: `own` as in [`Link::own`]. `giver` is the element that gives the value, when it is
    /// certain and the element isn't a copy: usvg drops the value when it names a resource the element
    /// is in.
    fn link(&mut self, (from, level): (usize, usize), prop: usize, value: &str, own: bool, giver: Option<XNode<'a, 'i>>) {
        for target in self.named(prop, value) {
            if BREAKABLE.contains(&prop) && giver.is_some_and(|g| g.ancestors().any(|a| a == target)) {
                continue;
            }
            let to = self.part(target, false);
            self.add(Link { from, to, own: own.then_some(prop) }, level);
        }
    }

    /// Links a part, by `n` at a level in it (`from`, as for [`Reader::link`]), to what the own
    /// `clip-path`, `mask` or `filter` of `n`, or of a copy of it when `copied`, names. `inherit` takes
    /// the parent's.
    fn link_own(&mut self, from: (usize, usize), n: XNode<'a, 'i>, prop: usize, copied: bool) {
        let mut next = Some(n);
        while let Some(e) = next {
            let own = self.own(e)[prop];
            if let Some(value) = own.value {
                let certain = e == n && !own.inherits;
                self.link(from, prop, value, certain, (certain && !copied).then_some(n));
            }
            next = e.parent_element().filter(|_| own.inherits);
        }
    }

    /// The pattern or filter whose content `n` has: itself or, when it is empty, the first one with
    /// any along its `href`s.
    fn holder(&self, n: XNode<'a, 'i>) -> Option<XNode<'a, 'i>> {
        let mut seen = HashSet::new();
        let mut next = Some(n);
        while let Some(e) = next.filter(|e| svg_name(*e) == svg_name(n) && seen.insert(e.id())) {
            if e.children().any(|c| is_part(&c)) {
                return Some(e);
            }
            next = shown_id(e).and_then(|id| self.ids.get(id)).copied();
        }
        None
    }

    /// Links the part at index `at` to the parts usvg converts while it converts this one.
    fn read(&mut self, at: usize, part: Part<'a, 'i>) {
        let clip = !part.shown && svg_name(part.node) == Some("clipPath");
        let first = |node| Step { node, place: Place::Child, around: [None; INHERITED], copied: false, depth: 1 };
        let mut stack: Vec<Step> = self.contents(at, part).into_iter().map(first).collect();
        let mut deepest = 0;
        let mut seen = HashSet::new();
        // The inherited properties some shape or text takes, by index, with what gives each, and the
        // level of the deepest one that takes it.
        let mut taken: HashMap<(usize, Giver), usize> = HashMap::new();
        while let Some(step) = stack.pop() {
            if seen.insert(step) {
                deepest = deepest.max(step.depth);
                for given in self.element(at, step, clip, &mut stack) {
                    let level = taken.entry(given).or_default();
                    *level = (step.depth + 1).max(*level);
                }
            }
        }
        self.heights.push(deepest + 1);
        for ((prop, giver), level) in taken {
            match giver {
                Some((n, copied)) => {
                    if let Some(value) = self.own(n).get(prop).and_then(|own| own.value) {
                        self.link((at, level), prop, value, true, (!copied).then_some(n));
                    }
                }
                None => self.link_around((at, level), part, prop),
            }
        }
    }

    /// The elements to read in a part. A filter and a pattern without content of its own have none:
    /// they are linked here, as are the clip path of a clip path and the mask of a mask.
    fn contents(&mut self, at: usize, part: Part<'a, 'i>) -> Vec<XNode<'a, 'i>> {
        let node = part.node;
        if part.shown {
            return vec![node];
        }
        self.note_given(node);
        match svg_name(node) {
            Some("clipPath") => self.link_own((at, 1), node, CLIP, false),
            Some("mask") => self.link_own((at, 1), node, MASK, false),
            Some(name @ ("pattern" | "filter")) => {
                let Some(holder) = self.holder(node) else { return vec![] };
                if holder != node {
                    let to = self.part(holder, false);
                    self.add(Link { from: at, to, own: None }, 1);
                    return vec![];
                }
                if name == "filter" {
                    self.link_images(at, node);
                    return vec![];
                }
            }
            _ => {}
        }
        node.children().filter(is_part).collect()
    }

    /// Notes in [`Reader::given`] what the elements inside resource `node` name of its own kind.
    fn note_given(&mut self, node: XNode<'a, 'i>) {
        let props: Vec<usize> = BREAKABLE.into_iter().filter(|p| svg_name(node) == SERVERS.get(*p).copied()).collect();
        if props.is_empty() {
            return;
        }
        for n in elements(node) {
            let own = self.own(n);
            for prop in &props {
                let Some(Own { value: Some(value), inherits: false, .. }) = own.get(*prop) else { continue };
                for target in self.named(*prop, value) {
                    self.given.insert((node.id(), target.id(), *prop));
                }
            }
        }
    }

    /// Links filter `node` to the elements its `feImage`s show.
    fn link_images(&mut self, at: usize, node: XNode<'a, 'i>) {
        for image in node.children().filter(|c| svg_name(*c) == Some("feImage")) {
            if let Some(target) = shown_id(image).and_then(|id| self.ids.get(id)).copied() {
                let to = self.part(target, true);
                self.add(Link { from: at, to, own: None }, 1);
            }
        }
    }

    /// Links part `at`, a clip path when `clip`, to what the element of `step` uses, and adds the
    /// elements inside it to `stack`. Gives the inherited properties it takes, by index, with what
    /// gives each.
    fn element(&mut self, at: usize, step: Step<'a, 'i>, clip: bool, stack: &mut Vec<Step<'a, 'i>>) -> Vec<(usize, Giver<'a, 'i>)> {
        let Step { node: n, place, mut around, copied, depth } = step;
        // Before the values, which are found by matching the style sheets' rules.
        let Some(name) = svg_name(n) else { return vec![] };
        let own = self.own(n);
        let hidden = own[DISPLAY].value == Some("none") && !own[DISPLAY].inherits;
        if !is_drawn(name, place, clip, hidden) {
            return vec![];
        }
        let (inside, copy): (Vec<_>, _) = match name {
            "use" => match self.measure.shows(n) {
                Shows::All(target) if !(clip && svg_name(target) == Some("symbol")) => (vec![(target, Place::Used)], true),
                // The other `<use>` shows nothing; this one is still an element with a child.
                Shows::Bare(_) => (vec![], true),
                _ => return vec![],
            },
            _ if name == "text" || place == Place::Text => (spans(n).map(|c| (c, Place::Text)).collect(), copied),
            "a" | "g" | "svg" | "switch" | "symbol" => (n.children().filter(is_part).map(|c| (c, Place::Child)).collect(), copied),
            _ => (vec![], copied),
        };
        let from = (at, depth + 1);
        if place != Place::Text {
            self.link_own(from, n, CLIP, copied);
        }
        if place != Place::Text && !clip {
            self.link_own(from, n, MASK, copied);
            // What inherits a `filter` usvg drops keeps it.
            let kept = |r: &mut Self| inside.iter().any(|(c, _)| svg_name(*c).is_some() && r.own(*c)[FILTER].inherits);
            if copied || !self.unfiltered.contains(&n.id()) || (name == "use" && inside.is_empty()) || kept(self) {
                self.link_own(from, n, FILTER, copied);
            }
        }
        for (prop, (own, giver)) in own.iter().zip(&mut around).enumerate().filter(|_| !clip) {
            match own.value {
                // Whichever elements inside `n` take it.
                Some(value) if own.inherits => self.link((at, ANYWHERE), prop, value, false, None),
                Some(_) => *giver = Some((n, copied)),
                None => {}
            }
        }
        // The line under, over or through a span has the paints of the element that asks for it, which
        // may be a hidden span around it. Whether a span inside is drawn without that line isn't read.
        let line = |v: &str| v.split(' ').any(|v| matches!(v, "underline" | "overline" | "line-through"));
        let lined = !inside.is_empty() && (own[DECORATION].inherits || own[DECORATION].value.is_some_and(line));
        stack.extend(inside.into_iter().map(|(node, place)| Step { node, place, around, copied: copy, depth: depth + 1 }));
        let uses = if clip {
            0
        } else if is_shape(name) {
            INHERITED
        } else if (place == Place::Text && (!hidden || lined)) || matches!(name, "text" | "use") {
            PAINTS
        } else {
            0
        };
        around.into_iter().enumerate().take(uses).collect()
    }

    /// Links `part`, by an element at a level in it (`from`, as for [`Reader::link`]), to what the
    /// inherited property at index `prop` names around its contents: in the resource itself, or the
    /// nearest element around it that gives the property.
    fn link_around(&mut self, from: (usize, usize), part: Part<'a, 'i>, prop: usize) {
        let Part { node, shown } = part;
        let mut next = if shown { node.parent_element() } else { Some(node) };
        // An `inherit` holds a value of its own that usvg doesn't drop with the one it was taken from.
        let mut certain = true;
        while let Some(e) = next {
            let own = self.own(e)[prop];
            certain &= !own.inherits;
            if let Some(value) = own.value {
                self.link(from, prop, value, certain && e == node, certain.then_some(e));
            }
            next = e.parent_element().filter(|_| own.value.is_none() || own.inherits);
        }
    }

    /// Does usvg drop link `l` (`fix_recursive_patterns` and `fix_recursive_links`): one of a
    /// resource to itself, or back to a resource earlier in the document that names it by the same
    /// property?
    fn dropped(&self, l: &Link) -> bool {
        let Some(prop) = l.own.filter(|p| BREAKABLE.contains(p)) else { return false };
        let (Some(from), Some(to)) = (self.parts.get(l.from), self.parts.get(l.to)) else { return false };
        if from.shown || svg_name(from.node) != svg_name(to.node) {
            return false;
        }
        if l.from == l.to {
            return true;
        }
        // usvg finds patterns by id, so another with the id of either may make it drop the link
        // the other way instead.
        let twice = |p: &Part| id_of(p.node).is_some_and(|id| self.repeated.contains(id));
        let back =
            self.given.contains(&(to.node.id(), from.node.id(), prop)) || self.links.contains_key(&Link { from: l.to, to: l.from, own: Some(prop) });
        to.node.id().get() < from.node.id().get() && back && !(prop <= STROKE && (twice(from) || twice(to)))
    }

    /// Is there a circle among the parts the root leads to that doesn't end, or that nests too deep
    /// before it does?
    fn has_circle(&self) -> bool {
        // The parts each part leads to, and those leading to it.
        let (mut to, mut back) = (vec![vec![]; self.parts.len()], vec![vec![]; self.parts.len()]);
        // The level of the deepest element in the first part that leads to the second.
        let mut levels = Levels::new();
        for (l, level) in self.links.iter().filter(|(l, _)| !self.dropped(l)) {
            if let (Some(to), Some(back)) = (to.get_mut(l.from), back.get_mut(l.to)) {
                let deepest = levels.entry((l.from, l.to)).or_insert_with(|| {
                    to.push(l.to);
                    back.push(l.from);
                    0
                });
                *deepest = self.height(l.from).min(*level).max(*deepest);
            }
        }
        let is_marker = |at: usize| self.parts.get(at).is_some_and(|p| svg_name(p.node) == Some("marker"));
        // How deep the circles of markers, and the parts behind them, nest on the deepest way to each
        // part from the groups before it: `None` for a part none of them leads to. Circles that don't
        // lead to each other don't nest in each other, nor does the art beside the element that leads
        // to a part. What is around the first circle is left to `depth`.
        let mut around: Vec<Option<usize>> = vec![None; self.parts.len()];
        for circle in circles(&to, &back) {
            // How deep what is around each part nests: `None` before the first circle.
            let nested = if let [only] = circle[..] {
                // A marker isn't drawn in itself.
                if !is_marker(only) && to.get(only).is_some_and(|to| to.contains(&only)) {
                    return true;
                }
                vec![(only, around.get(only).copied().flatten().filter(|before| *before > 0))]
            } else if circle.iter().all(|at| is_marker(*at)) {
                self.marker_depths(&circle, &to, &levels, &around).into_iter().map(|(at, before)| (at, Some(before))).collect()
            } else {
                return true;
            };
            for (at, before) in nested {
                if before.is_some_and(|before| before + self.height(at) > MAX_ELEMENT_DEPTH) {
                    return true;
                }
                for next in to.get(at).into_iter().flatten() {
                    let nested = before.map_or(0, |before| before + level(&levels, at, *next));
                    if let Some(around) = around.get_mut(*next) {
                        *around = (*around).max(Some(nested));
                    }
                }
            }
        }
        false
    }

    /// How deep the elements in the part at index `at` are, with the part itself.
    fn height(&self, at: usize) -> usize {
        self.heights.get(at).copied().unwrap_or(0)
    }

    /// How deep what is around each marker of `circle` nests on the deepest way to it, with what is
    /// `around` the one the way starts at. In each marker on the way, only what is around the element that
    /// leads to the next counts (`levels`). usvg draws no marker inside itself, so a way has each marker
    /// once. Stops at the first way that is too deep. Once the looks at its links are used up
    /// ([`LINK_LOOKS`]), each marker counts as nested in all the others. Each circle has looks of its own,
    /// because the order the circles are read in isn't fixed.
    fn marker_depths(&self, circle: &[usize], to: &[Vec<usize>], levels: &Levels, around: &[Option<usize>]) -> Vec<(usize, usize)> {
        let members: HashSet<usize> = circle.iter().copied().collect();
        let inside = |at: &usize| {
            let next: HashSet<usize> = to.get(*at).into_iter().flatten().copied().filter(|next| next != at && members.contains(next)).collect();
            (*at, next)
        };
        let links: HashMap<usize, HashSet<usize>> = circle.iter().map(inside).collect();
        let looks = (LOOKS / self.links.len().max(1)).clamp(1, LINK_LOOKS);
        let mut left = links.values().map(HashSet::len).sum::<usize>().saturating_mul(looks);
        let mut depths: HashMap<usize, usize> = HashMap::new();
        // Markers to follow, each with how deep what is around it nests, and how many markers of the
        // way are around it.
        let entered = |at: &usize| around.get(*at).copied().flatten().map(|before| (*at, before, 0));
        let mut stack: Vec<(usize, usize, usize)> = circle.iter().filter_map(entered).collect();
        // The markers around the one being followed, and the same ones to look one up.
        let (mut way, mut drawn) = (vec![], HashSet::new());
        while let Some((at, before, markers)) = stack.pop() {
            for left_behind in way.drain(markers..) {
                drawn.remove(&left_behind);
            }
            let deepest = depths.entry(at).or_default();
            *deepest = before.max(*deepest);
            if before + self.height(at) > MAX_ELEMENT_DEPTH {
                break;
            }
            way.push(at);
            drawn.insert(at);
            let Some(next) = links.get(&at) else { continue };
            let Some(fewer) = left.checked_sub(next.len()) else {
                let before = circle.iter().filter_map(|at| around.get(*at).copied().flatten()).max().unwrap_or(0);
                let leading = |at: &usize| links.get(at).into_iter().flatten().map(|next| level(levels, *at, *next)).max().unwrap_or(0);
                let all = before + circle.iter().map(leading).sum::<usize>();
                return circle.iter().map(|at| (*at, all - leading(at))).collect();
            };
            left = fewer;
            stack.extend(next.iter().filter(|at| !drawn.contains(*at)).map(|next| (*next, before + level(levels, at, *next), way.len())));
        }
        depths.into_iter().collect()
    }
}

/// The level of the deepest element in the first part that leads to the second, from 1 for the part
/// itself.
type Levels = HashMap<(usize, usize), usize>;

fn level(levels: &Levels, from: usize, to: usize) -> usize {
    levels.get(&(from, to)).copied().unwrap_or(0)
}

/// The groups of parts that lead to each other, among those the first part leads to; a part in no
/// circle is a group of its own. Each group comes before those it leads to. `to` and `back` hold the
/// parts each part leads to and is led to by.
fn circles(to: &[Vec<usize>], back: &[Vec<usize>]) -> Vec<Vec<usize>> {
    // Each part after those it leads to, as far as circles allow.
    let (mut reached, mut order) = (HashSet::new(), vec![]);
    let mut stack = vec![(0, false)];
    while let Some((at, done)) = stack.pop() {
        if done {
            order.push(at);
        } else if reached.insert(at) {
            stack.push((at, true));
            stack.extend(to.get(at).into_iter().flatten().map(|to| (*to, false)));
        }
    }
    // From the last one, the parts that lead to it and aren't in a group yet are its group.
    let mut groups = vec![];
    for at in order.into_iter().rev() {
        let (mut group, mut stack) = (vec![], vec![at]);
        while let Some(at) = stack.pop() {
            if reached.remove(&at) {
                group.push(at);
                stack.extend(back.get(at).into_iter().flatten());
            }
        }
        if !group.is_empty() {
            groups.push(group);
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">{body}</svg>"#)
    }

    fn is_endless(body: &str) -> bool {
        endless(&roxmltree::Document::parse(&svg(body)).unwrap())
    }

    /// `body` isn't endless, and usvg reads it to the end.
    fn assert_read(body: &str) {
        assert!(!is_endless(body), "{body}");
        let tree = usvg::Tree::from_str(&svg(body), &usvg::Options::default()).unwrap();
        assert_eq!(tree.size().width(), 10.0, "{body}");
    }

    /// Pattern `id` whose rectangle has the attributes `rect`.
    fn pattern(id: &str, rect: &str) -> String {
        format!("<pattern id='{id}' width='4' height='4' patternUnits='userSpaceOnUse'><rect width='2' height='2' {rect}/></pattern>")
    }

    const FILLED: &str = "<rect width='9' height='9' fill='url(#a)'/>";

    #[test]
    fn three_patterns_in_a_circle_are_endless() {
        let ring = |links: [&str; 3]| {
            let [a, b, c] = links;
            format!("{}{}{}{FILLED}", pattern("a", a), pattern("b", b), pattern("c", c))
        };
        assert!(is_endless(&ring(["fill='url(#b)'", "fill='url(#c)'", "fill='url(#a)'"])));
        assert!(is_endless(&ring(["stroke='url(#b)'", "style='fill:url(#c)'", "fill='url(#a) red'"])));
        let sheet = "<style>rect:first-child{fill:url(#b)}rect.c:first-child{fill:url(#c)}</style>";
        assert!(is_endless(&format!("{sheet}{}", ring(["", "class='c' style='stroke:none'", "style='fill:url(#a)'"]))));
        // The last value counts: the circle is open.
        assert_read(&format!("{sheet}{}", ring(["style='fill:red'", "class='c'", "style='fill:url(#a)'"])));
        assert_read(&ring(["fill='url(#b)'", "fill='url(#c)'", "fill='red'"]));
    }

    #[test]
    fn a_circle_by_fill_and_stroke_is_endless() {
        assert!(is_endless(&format!("{}{}{FILLED}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"))));
        // usvg breaks these.
        assert_read(&format!("{}{}{FILLED}", pattern("a", "fill='url(#b)'"), pattern("b", "fill='url(#a)'")));
        assert_read(&format!("{}{FILLED}", pattern("a", "fill='url(#a)' stroke='url(#a)'")));
    }

    #[test]
    fn a_paint_from_around_a_pattern_counts() {
        let around = |rect: &str| format!("<g fill='url(#a)'><defs>{}</defs><rect width='9' height='9'/></g>", pattern("a", rect));
        assert!(is_endless(&around("")));
        assert_read(&around("fill='red'"));
        // usvg drops a pattern's own link to itself.
        let own = pattern("a", "").replacen("<pattern", "<pattern fill='url(#a)'", 1);
        assert_read(&format!("{own}{FILLED}"));
    }

    #[test]
    fn a_pattern_with_the_content_of_another_counts() {
        let linked = format!("<pattern id='a' href='#b' width='4' height='4'/>{}{FILLED}", pattern("b", "fill='url(#a)'"));
        assert!(is_endless(&linked));
        // Links that only end in themselves hold no content.
        let empty = format!("<pattern id='a' href='#b'/><pattern id='b' href='#a'/>{FILLED}");
        assert!(!is_endless(&empty));
    }

    #[test]
    fn circles_of_clip_paths_and_masks_are_endless() {
        let shape = "<rect width='5' height='5' fill='white'/>";
        for (element, property) in [("clipPath", "clip-path"), ("mask", "mask")] {
            let ring = |ids: &[&str]| -> String {
                let next = ids.iter().cycle().skip(1);
                let resources: String =
                    ids.iter().zip(next).map(|(id, next)| format!("<{element} id='{id}' {property}='url(#{next})'>{shape}</{element}>")).collect();
                format!("{resources}<rect width='9' height='9' {property}='url(#a)'/>{shape}")
            };
            assert!(is_endless(&ring(&["a", "b", "c"])), "{element}");
            assert_read(&ring(&["a", "b"]));
            assert_read(&ring(&["a"]));
        }
        // By what they hold.
        let held = "<clipPath id='a'><use href='#u' clip-path='url(#b)'/></clipPath><clipPath id='b'><rect width='5' height='5' clip-path='url(#c)'/></clipPath>\
                    <clipPath id='c'><rect width='5' height='5' clip-path='url(#a)'/></clipPath><rect id='u' width='9' height='9' clip-path='url(#a)'/>";
        assert!(is_endless(held));
        // Paints and masks inside a clip path are not used.
        let unused = format!(
            "{}<clipPath id='c'><rect width='5' height='5' fill='url(#a)' mask='url(#a)'/></clipPath>{FILLED}",
            pattern("a", "clip-path='url(#c)'")
        );
        assert_read(&unused);
    }

    #[test]
    fn a_circle_of_a_pattern_and_a_mask_is_endless() {
        let mask = "<mask id='m'><rect width='9' height='9' fill='url(#a)'/></mask>";
        assert!(is_endless(&format!("{}{mask}{FILLED}", pattern("a", "mask='url(#m)'"))));
        assert_read(&format!("{}{mask}{FILLED}", pattern("a", "fill='red'")));
    }

    #[test]
    fn a_filter_shown_through_an_image_of_itself_is_endless() {
        let filter = |inner: &str, outer: &str| {
            format!("<filter id='f'><feImage href='#x'/></filter><g id='x' {outer}><rect width='5' height='5' {inner}/></g>")
        };
        assert!(is_endless(&filter("filter='url(#f)'", "")));
        // usvg drops the `filter` of the element a `feImage` shows.
        assert_read(&filter("", "filter='url(#f)'"));
        assert_read(&format!("{}<rect width='5' height='5' filter='url(#f)'/>", filter("", "")));
        // What inherits that `filter` keeps it, also in the copy a `<use>` makes.
        assert!(is_endless(&filter("filter='inherit'", "filter='url(#f)'")));
        let copy = "<filter id='f'><feImage href='#x'/></filter><use id='x' href='#y' filter='url(#f)'/>";
        assert!(is_endless(&format!("{copy}<defs><rect id='y' width='5' height='5' filter='inherit'/></defs>")));
        assert_read(&format!("{copy}<defs><rect id='y' width='5' height='5'/></defs>"));
    }

    #[test]
    fn circles_of_markers_end() {
        let marker = |id: &str| format!("<marker id='{id}' markerWidth='3' markerHeight='3'><path d='M0 0h1v1'/></marker>");
        let sheet = "<style>path{marker-start:url(#a);marker-end:url(#b)}</style>";
        assert_read(&format!("{sheet}{}{}<path d='M0 0h9v9'/>", marker("a"), marker("b")));
        // Two markers in a circle nest in each other, `levels` groups deep each.
        let deep = |levels: usize| {
            let marker = |id: &str, next: &str| {
                let (open, close) = ("<g>".repeat(levels), "</g>".repeat(levels));
                format!("<marker id='{id}' markerWidth='3' markerHeight='3'>{open}<path d='M0 0h1' marker-start='url(#{next})'/>{close}</marker>")
            };
            format!("{}{}<path d='M0 0h9' marker-start='url(#a)'/>", marker("a", "b"), marker("b", "a"))
        };
        assert_read(&deep(20));
        assert!(is_endless(&deep(MAX_ELEMENT_DEPTH / 2)));
        // A pattern is converted again for each marker it is in a circle with.
        let painted = "<marker id='m' markerWidth='3' markerHeight='3'><rect width='1' height='1' fill='url(#a)'/></marker>";
        let pattern_of = "<pattern id='a' width='4' height='4'><path d='M0 0h1' marker-start='url(#m)'/></pattern>";
        assert!(is_endless(&format!("{painted}{pattern_of}{FILLED}")));
        // A marker leads to the circle behind it.
        let behind = "<marker id='m' markerWidth='3' markerHeight='3'><rect width='1' height='1' fill='url(#a)'/></marker><path d='M0 0h9' marker='none' style='marker:url(#m)'/>";
        let patterns = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert!(is_endless(&format!("{patterns}{behind}")));
        // Also behind two markers that use each other: usvg drops neither link.
        let two = "<marker id='m' markerWidth='3' markerHeight='3'><path d='M0 0h1' marker-start='url(#n)'/><rect width='1' height='1' fill='url(#a)'/></marker>\
                   <marker id='n' markerWidth='3' markerHeight='3'><path d='M0 0h1' marker-start='url(#m)'/></marker><path d='M0 0h9' marker-start='url(#n)'/>";
        assert!(is_endless(&format!("{patterns}{two}")));
    }

    /// Only circles of markers that lead to each other add up. Each pair here nests four deep: two
    /// markers with a path each.
    #[test]
    fn circles_of_markers_nest_only_along_a_way() {
        let marker = |id: &str, links: &str| format!("<marker id='{id}' markerWidth='3' markerHeight='3'><path d='M0 0h1' {links}/></marker>");
        let pairs = MAX_ELEMENT_DEPTH / 4 + 1;
        // Pairs next to each other, each drawn by a path of its own.
        let apart: String = (0..pairs)
            .map(|i| {
                let (a, b) = (format!("a{i}"), format!("b{i}"));
                let pair = [marker(&a, &format!("marker-start='url(#{b})'")), marker(&b, &format!("marker-start='url(#{a})'"))].concat();
                format!("{pair}<path d='M0 0h9' marker-start='url(#{a})'/>")
            })
            .collect();
        assert_read(&apart);
        // Each pair leads to the next through a marker in no circle, with its path `levels` groups deep.
        let chain = |pairs: usize, levels: usize| {
            let (open, close) = ("<g>".repeat(levels), "</g>".repeat(levels));
            let markers: String = (0..pairs)
                .map(|i| {
                    let (a, b, c) = (format!("a{i}"), format!("b{i}"), format!("c{i}"));
                    let second = format!("marker-start='url(#{a})' marker-end='url(#{c})'");
                    let between = marker(&c, &format!("marker-start='url(#a{})'", i + 1));
                    let between = between.replace("<path", &format!("{open}<path")).replace("</marker>", &format!("{close}</marker>"));
                    [marker(&a, &format!("marker-start='url(#{b})'")), marker(&b, &second), between].concat()
                })
                .collect();
            format!("{markers}<path d='M0 0h9' marker-start='url(#a0)'/>")
        };
        // Six levels a pair with the marker behind it.
        assert!(!is_endless(&chain(MAX_ELEMENT_DEPTH / 6, 0)));
        assert!(is_endless(&chain(MAX_ELEMENT_DEPTH / 6 + 1, 0)));
        // The groups between the circles count too.
        assert!(!is_endless(&chain(4, MAX_ELEMENT_DEPTH / 4 - 6)));
        assert!(is_endless(&chain(4, MAX_ELEMENT_DEPTH / 4)));
    }

    /// A marker nests in what is around the element that uses it, not in the art beside that one: here
    /// in circles, in the marker between two of them, and in one whose ways aren't all followed.
    #[test]
    fn art_beside_the_use_of_a_marker_does_not_nest() {
        let (open, close) = ("<g>".repeat(MAX_ELEMENT_DEPTH / 2), "</g>".repeat(MAX_ELEMENT_DEPTH / 2));
        let deep = |inside: &str| format!("{open}{inside}{close}");
        let art = deep("<rect width='1' height='1'/>");
        let using = |next: &str| format!("<path d='M0 0h1' marker-start='url(#{next})'/>");
        let marker = |id: &str, inside: &str| format!("<marker id='{id}' markerWidth='3' markerHeight='3'>{art}{inside}</marker>");
        let drawn = |markers: &[String]| format!("{}<path d='M0 0h9' marker-start='url(#a)'/>", markers.concat());
        let pairs = |b: &str, between: &str| {
            let first = [marker("a", &using("b")), marker("b", b), marker("c", between)];
            drawn(&[first.concat(), marker("d", &using("e")), marker("e", &using("d"))])
        };
        let (back, on) = (format!("{}{}", using("a"), using("c")), using("d"));
        assert!(!is_endless(&pairs(&back, &on)));
        // Around the element that uses the next marker, the same groups count.
        assert!(is_endless(&pairs(&format!("{}{}", using("a"), deep(&using("c"))), &on)));
        assert!(is_endless(&pairs(&back, &deep(&on))));
        // So they do when the paint comes from a group around the elements that take it.
        let given = |inside: &str| format!("<g marker-start='url(#d)'>{inside}</g>");
        assert!(!is_endless(&pairs(&back, &given("<path d='M0 0h1'/>"))));
        assert!(is_endless(&pairs(&back, &given(&deep("<path d='M0 0h1'/>")))));
        // Ten that all use each other, whose ways aren't all followed.
        let ids: Vec<String> = ["a".to_string()].into_iter().chain((1..10).map(|i| format!("c{i}"))).collect();
        let others = |id: &String| ids.iter().filter(|other| *other != id).map(|other| using(other)).collect::<String>();
        assert!(!is_endless(&drawn(&ids.iter().map(|id| marker(id, &others(id))).collect::<Vec<_>>())));
    }

    /// Markers that use each other nest only along a way through them: one that uses many others, which
    /// use only it, nests two markers deep however many there are.
    #[test]
    fn markers_next_to_each_other_in_a_circle_do_not_nest() {
        let marker = |id: &str, next: &[String]| {
            let paths: String = next.iter().map(|next| format!("<path d='M0 0h1' marker-start='url(#{next})'/>")).collect();
            format!("<marker id='{id}' markerWidth='3' markerHeight='3'>{paths}</marker>")
        };
        let drawn = "<path d='M0 0h9' marker-start='url(#m)'/>";
        // Two levels a marker, so these come to more than the limit when they are added up.
        let many = MAX_ELEMENT_DEPTH / 2;
        let ids: Vec<String> = (0..many).map(|i| format!("s{i}")).collect();
        let around: String = ids.iter().map(|id| marker(id, &["m".into()])).collect();
        let star = format!("{}{around}{drawn}", marker("m", &ids));
        assert_read(&star);
        // As many, each leading to the next, do nest.
        let ring: String =
            ids.iter().zip(ids.iter().skip(1).chain([&"m".to_string()])).map(|(id, next)| marker(id, std::slice::from_ref(next))).collect();
        assert!(is_endless(&format!("{}{ring}{drawn}", marker("m", &ids[..1]))));
        // Ten that all use each other have nearly a million ways through them, which aren't all
        // followed. They count as nested in one another, which is still within the limit.
        let all: Vec<String> = (0..10).map(|i| format!("c{i}")).collect();
        let others = |id: &String| all.iter().filter(|other| *other != id).cloned().collect::<Vec<_>>();
        let every: String = all.iter().map(|id| marker(id, &others(id))).collect();
        let every_drawn = format!("{every}<path d='M0 0h9' marker-start='url(#c0)'/>");
        assert!(!is_endless(&every_drawn));
        // Nor do they change how another circle counts.
        assert!(!is_endless(&format!("{star}{every_drawn}")));
        // Together with the many above, which count as nested too then, they are past it.
        let every = every.replacen("</marker>", "<path d='M0 0h1' marker-start='url(#m)'/></marker>", 1);
        let both = marker("m", &[ids, vec!["c0".into()]].concat());
        assert!(is_endless(&format!("{both}{around}{every}{drawn}")));
    }

    /// What each of these masks holds is a hundredth of the size of what the one before holds, so every
    /// lap through them is smaller, and usvg would go on until a size is too small for a number. They
    /// are refused for the links between them, whatever their size. The first assertion fails when the
    /// check doesn't follow the `mask` of a shape inside a mask.
    #[test]
    fn a_ring_of_masks_that_shrink_on_each_lap_is_endless() {
        let mask = |id: &str, next: &str| {
            let shape = format!("<rect width='50%' height='50%' fill='white' {next}/>");
            format!("<mask id='{id}'><svg width='1%' height='1%'>{shape}</svg></mask>")
        };
        let ring = |last: &str| {
            let masks = [mask("a", "mask='url(#b)'"), mask("b", "mask='url(#c)'"), mask("c", last)].concat();
            format!("{masks}<rect width='9' height='9' mask='url(#a)'/><rect width='9' height='9'/>")
        };
        assert!(is_endless(&ring("mask='url(#a)'")));
        // The same masks in a row end after the third.
        assert_read(&ring(""));
    }

    #[test]
    fn a_circle_that_uses_show_is_endless() {
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        // A symbol copied with the group around it isn't drawn, and is when a `<use>` shows it.
        let symbol = format!("<defs><g id='g'><symbol id='s'>{FILLED}</symbol></g></defs>");
        assert!(is_endless(&format!("{circle}{symbol}<use href='#s'/><use href='#g'/>")));
        assert_read(&format!("{circle}{symbol}<use href='#g'/>"));
        // Of two `<use>`s of each other, the one drawn first keeps its own paints.
        let uses = "<use id='u' href='#v' stroke='url(#b)'/><use id='v' href='#u'/>";
        let held = format!("<pattern id='a' width='4' height='4'>{uses}</pattern>{}{FILLED}", pattern("b", "fill='url(#a)'"));
        assert!(is_endless(&held));
    }

    /// usvg drops the links that make a circle also from elements it doesn't draw, and by all the
    /// resources an element is in.
    #[test]
    fn links_dropped_for_undrawn_elements_make_no_circle() {
        let holding = |inside: &str| format!("<pattern id='a' width='4' height='4'><rect width='2' height='2' stroke='url(#b)'/>{inside}</pattern>");
        let b = pattern("b", "fill='url(#a)'");
        assert!(is_endless(&format!("{}{b}{FILLED}", holding(""))));
        assert_read(&format!("{}{FILLED}", holding(&b)));
        assert_read(&format!("{}{b}{FILLED}", holding("<g display='none'><rect width='2' height='2' fill='url(#b)'/></g>")));
    }

    #[test]
    fn a_circle_nothing_draws_is_read() {
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert_read(&format!("{circle}<rect width='9' height='9'/>"));
        assert_read(&format!("{circle}<g display='none'>{FILLED}</g><rect width='9' height='9'/>"));
        assert!(is_endless(&format!("{circle}<symbol id='s'>{FILLED}</symbol><use href='#s'/>")));
    }

    /// A `url()` names the last element with its id, a `<use>` shows the first.
    #[test]
    fn an_id_given_twice_names_the_last() {
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert!(is_endless(&format!("{}{circle}{FILLED}", pattern("a", "fill='red'"))));
        assert_read(&format!("{circle}{}{FILLED}", pattern("a", "fill='red'")));
        assert_read(&format!("<defs><rect id='u' width='1' height='1'/><g id='u'>{FILLED}</g></defs>{circle}<use href='#u'/>"));
        // An unused pattern with a repeated id changes which link usvg drops: here the one from `a`
        // to `b`, which leaves the circle through `c`.
        let a = pattern("a", "fill='url(#b)'").replace("</pattern>", "<rect width='2' height='2' fill='url(#c)'/></pattern>");
        let around = format!("{a}{}{}{FILLED}", pattern("b", "fill='url(#a)'"), pattern("c", "fill='url(#b)'"));
        assert!(is_endless(&format!("{}{around}", pattern("b", "fill='url(#a)'"))));
    }

    #[test]
    fn text_takes_paints_from_its_spans() {
        let circle = |text: &str| format!("<pattern id='a' width='4' height='4'>{text}</pattern>{}{FILLED}", pattern("b", "stroke='url(#a)'"));
        assert!(is_endless(&circle("<text>x<tspan fill='url(#b)'>y</tspan></text>")));
        // A shape inside a text is not read.
        assert!(!is_endless(&circle("<text>x<rect width='1' height='1' fill='url(#b)'/></text>")));
        // Nor are a hidden span's paints, but for a span inside it without its own.
        assert!(!is_endless(&circle("<text>x<tspan display='none' fill='url(#b)'>y</tspan></text>")));
        assert!(is_endless(&circle("<text>x<tspan display='none' fill='url(#b)'><tspan>y</tspan></tspan></text>")));
        // The line a hidden span asks for has its paints, also under a span with its own.
        let lined = |line: &str| circle(&format!("<text>x<tspan display='none' {line} fill='url(#b)'><tspan fill='red'>y</tspan></tspan></text>"));
        assert!(is_endless(&lined("text-decoration='underline'")));
        assert!(is_endless(&lined("style='text-decoration:overline line-through'")));
        assert!(!is_endless(&lined("text-decoration='none'")));
        assert!(!is_endless(&lined("")));
        // A span takes an id from a pattern before it.
        let circle = format!("{}{}", pattern("a", "fill='url(#b)'"), pattern("b", "stroke='url(#a)'"));
        assert_read(&format!("{circle}<text><tspan id='a'>x</tspan></text>{FILLED}"));
        assert!(is_endless(&format!("<text><tspan id='a'>x</tspan></text>{circle}{FILLED}")));
    }

    #[test]
    fn a_paint_nothing_takes_makes_no_circle() {
        let circle = |inside: &str| {
            let group = format!("<pattern id='a' width='4' height='4'><g fill='url(#b)'>{inside}</g></pattern>");
            format!("{group}{}{FILLED}", pattern("b", "stroke='url(#a)'"))
        };
        assert_read(&circle("<rect width='2' height='2' fill='red'/>"));
        assert!(is_endless(&circle("<rect width='2' height='2' fill='red'/><rect width='2' height='2'/>")));
    }
}
