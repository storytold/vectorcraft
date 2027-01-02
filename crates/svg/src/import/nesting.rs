//! The deepest usvg may go in an SVG, for [`height`](super::depth::height): the longest way from the
//! root through what each element holds, shows and links to.
//!
//! It is a bound, not usvg's own way. Which value of a property wins depends on usvg's cascade (the
//! order of its rules, `!important`, `inherit`), so every value usvg could use is followed: each
//! attribute, each declaration of a matching rule and each one of a `style`, whether it wins or not.
//! The rules are read and matched with the reader usvg uses. The deepest way through all of them is at
//! least as deep as the one usvg takes, for an SVG in which usvg's ends.
//!
//! What a link leads to counts where usvg converts it:
//!
//! - a clip path, mask or filter at the element that names it, and at any element inside that could
//!   take the link over with `inherit`;
//! - a fill, stroke or marker at every element inside the one that names it;
//! - the elements a linked one stands in give it their paints and links too, although the way to it
//!   does not pass through them.
//!
//! Links can lead in a circle. usvg leaves out the shortest circles, and draws no marker inside
//! itself, so a way can still go around once and leave the circle somewhere else. What links usvg
//! follows changes on the way only when it enters another marker, or a clip path, whose elements have
//! no paints, markers, masks or filters. A way that leaves a circle therefore needs to enter each
//! marker of it at most once, and each other linked element at most once before each such change and
//! once after the last. A circle counts as deep as all of that together. A way that stays in a circle
//! usvg doesn't leave out isn't measured.
//!
//! `context-fill` and `context-stroke` take a paint of the nearest `<use>` that shows an element or is
//! clipped, masked or filtered by it, or of the shape whose marker holds it. The tree usvg makes then
//! holds the pattern of that paint under the element, and is read and dropped by recursion too. So a
//! paint also counts under the elements that could take it, fill or stroke alike ([`Deep::taken`]). A
//! pattern, mask or filter whose own art takes a paint from outside is converted once, and keeps what
//! it took wherever it is used again. What that was isn't known here, so every pattern that could have
//! been taken, one in another, counts ([`Tree::taken_and_kept`]).

use std::cell::LazyCell;
use std::collections::{HashMap, HashSet};

use craft_svg::tree::usvg::roxmltree;

use super::budget::{Measure, Shows, is_part, svg_name};
use super::by_node::ByNode;
use super::css::XNode;
use super::depth::{by_id, urls};

/// Properties whose value an element's descendants use too: what they name is converted at each
/// descendant, under everything between.
const PAINTS: [&str; 2] = ["fill", "stroke"];

/// Properties used as [`PAINTS`] are, which name markers.
const MARKERS: [&str; 4] = ["marker", "marker-start", "marker-mid", "marker-end"];

/// Is `value`, of one of [`PAINTS`], a paint taken from what shows the element?
fn is_context(value: &str) -> bool {
    matches!(value.trim(), "context-fill" | "context-stroke")
}

/// Properties an element's descendants use only with the value `inherit`.
const GROUP_LINKS: [&str; 3] = ["clip-path", "mask", "filter"];

/// The elements whose `href` usvg follows as it converts them. What a `<use>` shows counts as a part
/// of it ([`Tree::shown`]), and the other links (`<a>`, `<tref>`, `<textPath>`) lead to nothing usvg
/// converts there.
const FOLLOWED: [&str; 5] = ["linearGradient", "radialGradient", "pattern", "filter", "feImage"];

/// What an element could use of its properties and `href`, whichever values win.
#[derive(Default)]
struct Links<'a, 'i> {
    /// What [`PAINTS`] name.
    paints: Vec<XNode<'a, 'i>>,
    /// One of [`PAINTS`] could be `context-fill` or `context-stroke`.
    takes: bool,
    /// What [`MARKERS`] name.
    markers: Vec<XNode<'a, 'i>>,
    /// What [`GROUP_LINKS`] and a followed `href` name.
    own: Vec<XNode<'a, 'i>>,
    /// One of [`GROUP_LINKS`] could be the parent's.
    inherits: bool,
}

impl<'a, 'i> Links<'a, 'i> {
    /// Adds what property `name` leads to with `value`. `named` gives the element an id names.
    fn add(&mut self, name: &str, value: &str, named: &impl Fn(&str) -> Option<XNode<'a, 'i>>) {
        let into = if PAINTS.contains(&name) {
            self.takes |= is_context(value);
            &mut self.paints
        } else if MARKERS.contains(&name) {
            &mut self.markers
        } else if GROUP_LINKS.contains(&name) {
            self.inherits |= value == "inherit";
            &mut self.own
        } else {
            return;
        };
        // usvg reads no link whose id has a quote in it, except in a `filter` list.
        let read = |id: &&str| name == "filter" || !id.contains(['"', '\'']);
        into.extend(urls(value).filter(read).filter_map(named));
    }

    fn is_empty(&self) -> bool {
        !self.takes && !self.inherits && self.paints.is_empty() && self.markers.is_empty() && self.own.is_empty()
    }
}

/// Could declaration `d` lead somewhere? Most rules set colors, and needn't be matched.
fn sets_link(d: &simplecss::Declaration) -> bool {
    if PAINTS.contains(&d.name) {
        return d.value.contains("url") || is_context(d.value);
    }
    let group = GROUP_LINKS.contains(&d.name);
    (group || MARKERS.contains(&d.name)) && (d.value.contains("url") || group && d.value == "inherit")
}

/// The links of element `n`: `rules` are the style sheets' rules in `sheets` that set any, and `named`
/// gives the element an id names.
fn links_of<'a, 'i>(
    n: XNode<'a, 'i>,
    sheets: &Measure<'a, 'i>,
    rules: &[&simplecss::Rule<'a>],
    named: &impl Fn(&str) -> Option<XNode<'a, 'i>>,
) -> Links<'a, 'i> {
    let mut links = Links::default();
    let name = svg_name(n).unwrap_or_default();
    if FOLLOWED.contains(&name) {
        let hrefs = n.attributes().filter(|a| a.name() == "href").filter_map(|a| svgtypes::IRI::from_str(a.value()).ok());
        links.own.extend(hrefs.filter_map(|iri| named(iri.0)));
    }
    // Those of a gradient too: usvg doesn't use them for it, but what it holds can take them over.
    for a in n.attributes() {
        links.add(a.name(), a.value(), named);
    }
    let declared = rules.iter().filter(|rule| sheets.applies(rule, n)).flat_map(|rule| rule.declarations.iter().copied());
    for d in declared.chain(n.attribute("style").into_iter().flat_map(simplecss::DeclarationTokenizer::from)) {
        links.add(d.name, d.value, named);
    }
    // Many rules can name one element.
    for to in [&mut links.paints, &mut links.markers, &mut links.own].into_iter().filter(|to| to.len() > 1) {
        let mut seen = HashSet::new();
        to.retain(|n| seen.insert(*n));
    }
    links
}

/// A place on a way through the SVG.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Place<'a, 'i> {
    /// An element.
    At(XNode<'a, 'i>),
    /// The paints an element and the ones it stands in give to what they hold.
    PaintsOf(XNode<'a, 'i>),
    /// The clip paths, masks and filters `inherit` takes from an element.
    LinksOf(XNode<'a, 'i>),
}

/// What a step leads to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    /// An element the place holds.
    Part,
    /// The element a `<use>` shows.
    Shown,
    /// What one of [`PAINTS`] names.
    Paint,
    /// What one of [`MARKERS`] names, or one of [`GROUP_LINKS`] of a `<use>`.
    Marker,
    /// What one of [`GROUP_LINKS`] of another element, or an `href`, names.
    Link,
    /// [`Place::PaintsOf`] the elements around.
    PaintsAround,
    /// [`Place::LinksOf`] the elements around a `<use>`.
    UseLinksAround,
    /// [`Place::LinksOf`] the elements around another element.
    LinksAround,
}

impl By {
    /// A link, to the element of the SVG itself and not to a copy a `<use>` shows.
    fn follows_link(self) -> bool {
        matches!(self, By::Paint | By::Marker | By::Link)
    }

    /// What the step leads to takes the context paint of the place, a `<use>` or a marked element.
    fn gives_paint(self) -> bool {
        matches!(self, By::Shown | By::Marker | By::UseLinksAround)
    }

    /// The paints and markers of what the step leads to, and those of the place, can be of one element.
    fn keeps_paints(self) -> bool {
        matches!(self, By::Part | By::Shown | By::PaintsAround)
    }
}

/// A step from one place to another, down `levels` elements.
struct Step<'a, 'i> {
    to: Place<'a, 'i>,
    levels: usize,
    by: By,
}

/// How deep the ways from a place go.
#[derive(Clone, Copy, Default)]
struct Deep {
    /// All of them, the place itself included.
    whole: usize,
    /// Those after the first link they follow.
    linked: usize,
    /// Those to an element that could take a context paint, by what elements hold, `<use>`s show or are
    /// clipped, masked and filtered by, and markers draw: a paint of the place could be the one it
    /// takes. 0 without one.
    taken: usize,
    /// What the paints named by the place, what it holds and shows, and the elements around it lead
    /// to: a marker or mask of the place could take one of them. 0 without one.
    paint: usize,
}

/// The elements of an SVG with what usvg may convert at each.
struct Tree<'a, 'i> {
    /// What each `<use>` shows.
    shown: HashMap<XNode<'a, 'i>, XNode<'a, 'i>>,
    /// The links of the elements that have any.
    links: HashMap<XNode<'a, 'i>, Links<'a, 'i>>,
    /// Every element a link leads to.
    linked: HashSet<XNode<'a, 'i>>,
    /// How deep each element's own tree goes, itself and what `<use>`s in it show included.
    depths: ByNode<usize>,
    /// The elements that go in one more element each.
    wrapped: &'a HashSet<roxmltree::NodeId>,
}

impl<'a, 'i> Tree<'a, 'i> {
    /// `None` when matching the rules takes more tests than `budget` allows.
    fn of(xml: &'a roxmltree::Document<'i>, wrapped: &'a HashSet<roxmltree::NodeId>) -> Option<Self> {
        let sheets = Measure::new(xml);
        let rules = sheets.rules_setting(sets_link);
        // Read with the first link: most art has none.
        let ids = LazyCell::new(|| by_id(xml));
        let named = |id: &str| ids.get(id).copied();
        let mut tree = Tree { shown: HashMap::new(), links: HashMap::new(), linked: HashSet::new(), depths: ByNode::new(xml, 0), wrapped };
        // The elements found outside texts, and those in them.
        let (mut outside, mut inside) = (ByNode::new(xml, false), ByNode::new(xml, false));
        // Each with whether it is in a text, where usvg reads no `<use>`: `budget` hasn't measured
        // what one there names. A `<use>` can show a part of a text outside it.
        let mut todo = vec![(xml.root_element(), false)];
        while let Some((n, in_text)) = todo.pop() {
            let seen = if in_text { &mut inside } else { &mut outside };
            if seen.replace(n.id(), true) == Some(true) {
                continue;
            }
            let links = links_of(n, &sheets, &rules, &named);
            tree.linked.extend(links.paints.iter().chain(&links.markers).chain(&links.own));
            if !links.is_empty() {
                tree.links.insert(n, links);
            }
            if svg_name(n) != Some("use") {
                let in_text = in_text || svg_name(n) == Some("text");
                todo.extend(n.children().filter(is_part).map(|c| (c, in_text)));
            } else if !in_text && let Shows::All(shown) | Shows::Bare(shown) = sheets.shows(n) {
                tree.shown.insert(n, shown);
                todo.push((shown, false));
            }
        }
        if sheets.tests_past() {
            return None;
        }
        tree.measure_depths(xml.root_element());
        Some(tree)
    }

    /// The elements `n` holds, and the one it shows.
    fn parts(&self, n: XNode<'a, 'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
        n.children().filter(XNode::is_element).chain(self.shown.get(&n).copied())
    }

    /// Fills [`Tree::depths`] from `root` down, without recursion.
    fn measure_depths(&mut self, root: XNode<'a, 'i>) {
        let mut entered = ByNode::new(root.document(), false);
        // Each element with whether all it holds has been measured.
        let mut todo = vec![(root, false)];
        while let Some((n, measured)) = todo.pop() {
            if measured {
                let deepest = self.parts(n).map(|c| self.depth(c)).max().unwrap_or(0);
                let levels = self.levels(n);
                self.depths.replace(n.id(), levels + deepest);
            } else if entered.replace(n.id(), true) == Some(false) {
                todo.push((n, true));
                todo.extend(self.parts(n).map(|c| (c, false)));
            }
        }
    }

    /// The elements that `n` counts as: itself, and the one it goes in.
    fn levels(&self, n: XNode<'a, 'i>) -> usize {
        1 + usize::from(self.wrapped.contains(&n.id()))
    }

    fn depth(&self, n: XNode<'a, 'i>) -> usize {
        self.depths.get(n.id()).unwrap_or(0)
    }

    /// How deep `place` goes without following a link.
    fn own_depth(&self, place: Place<'a, 'i>) -> usize {
        match place {
            Place::At(n) => self.depth(n),
            Place::PaintsOf(_) | Place::LinksOf(_) => 0,
        }
    }

    fn inherits(&self, n: XNode<'a, 'i>) -> bool {
        self.links.get(&n).is_some_and(|l| l.inherits)
    }

    /// Could element `n` give itself, or what it holds, a context paint?
    fn takes(&self, n: XNode<'a, 'i>) -> bool {
        self.links.get(&n).is_some_and(|l| l.takes)
    }

    /// The steps a way can take from `place`.
    fn steps(&self, place: Place<'a, 'i>) -> Vec<Step<'a, 'i>> {
        let follow = |to: &[XNode<'a, 'i>], levels: usize, by: By| -> Vec<Step<'a, 'i>> {
            to.iter().map(|t| Step { to: Place::At(*t), levels, by }).collect()
        };
        let painted = |l: &Links<'a, 'i>, levels: usize| {
            let mut steps = follow(&l.paints, levels, By::Paint);
            steps.extend(follow(&l.markers, levels, By::Marker));
            steps
        };
        match place {
            Place::At(n) => {
                let depth = self.depth(n);
                let levels = self.levels(n);
                let part = |c, by| Step { to: Place::At(c), levels, by };
                let mut steps: Vec<_> = n.children().filter(XNode::is_element).map(|c| part(c, By::Part)).collect();
                steps.extend(self.shown.get(&n).map(|c| part(*c, By::Shown)));
                let shows = self.shown.contains_key(&n);
                if let Some(links) = self.links.get(&n) {
                    steps.extend(painted(links, depth));
                    let taken = self.parts(n).any(|c| self.inherits(c));
                    steps.extend(follow(&links.own, if taken { depth } else { levels }, if shows { By::Marker } else { By::Link }));
                }
                if let Some(around) = n.parent_element() {
                    // Reached by a link: no way passes the elements around it.
                    let linked = self.linked.contains(&n) && !matches!(svg_name(n), Some("linearGradient" | "radialGradient"));
                    if linked {
                        steps.push(Step { to: Place::PaintsOf(around), levels: depth, by: By::PaintsAround });
                    }
                    if (linked || shows) && self.inherits(n) {
                        let by = if shows { By::UseLinksAround } else { By::LinksAround };
                        steps.push(Step { to: Place::LinksOf(around), levels: depth, by });
                    }
                }
                steps
            }
            Place::PaintsOf(n) => {
                let mut steps = self.links.get(&n).map_or_else(Vec::new, |l| painted(l, 0));
                steps.extend(n.parent_element().map(|around| Step { to: Place::PaintsOf(around), levels: 0, by: By::PaintsAround }));
                steps
            }
            Place::LinksOf(n) => {
                let mut steps = self.links.get(&n).map_or_else(Vec::new, |l| follow(&l.own, 0, By::Link));
                let around = n.parent_element().filter(|_| self.inherits(n));
                steps.extend(around.map(|around| Step { to: Place::LinksOf(around), levels: 0, by: By::LinksAround }));
                steps
            }
        }
    }

    /// [`Deep::taken`] for a paint set at `place` itself, a context paint.
    fn taken_at(&self, place: Place<'a, 'i>) -> usize {
        match place {
            Place::At(n) if self.takes(n) => self.depth(n),
            Place::PaintsOf(n) if self.takes(n) => self.levels(n),
            _ => 0,
        }
    }

    /// [`Deep::taken`] by `step` from `place`, when `beyond` is how deep it leads.
    fn taken_by(place: Place<'a, 'i>, step: &Step<'a, 'i>, beyond: Deep) -> usize {
        let passes = match step.by {
            By::Paint => false,
            // The element that inherits the links gives them its paint.
            By::Link | By::LinksAround => matches!(place, Place::LinksOf(_)),
            _ => true,
        };
        if passes && beyond.taken > 0 { step.levels.saturating_add(beyond.taken) } else { 0 }
    }

    /// How deep the places of `circle` go, which all lead to one another: `deep` holds every other
    /// place they lead to.
    fn circle(&self, circle: &[Place<'a, 'i>], deep: &HashMap<Place<'a, 'i>, Deep>) -> Vec<Deep> {
        let inside: HashSet<_> = circle.iter().copied().collect();
        let mut entered = HashSet::new();
        let mut after = 0;
        let mut taken = circle.iter().map(|place| self.taken_at(*place)).max().unwrap_or(0);
        // The deepest element a paint names, by what it holds.
        let mut painted = None;
        for (place, step) in circle.iter().flat_map(|place| self.steps(*place).into_iter().map(move |step| (*place, step))) {
            let mut beyond = Deep::default();
            if !inside.contains(&step.to) {
                beyond = deep.get(&step.to).copied().unwrap_or_default();
                after = after.max(if step.by.follows_link() { beyond.whole } else { beyond.linked });
                taken = taken.max(Self::taken_by(place, &step, beyond));
            } else if step.by.follows_link() {
                entered.insert(step.to);
            }
            if step.by == By::Paint {
                painted = painted.max(Some(self.own_depth(step.to)));
            } else if step.by.keeps_paints() && beyond.paint > 0 {
                painted = painted.max(Some(0));
            }
        }
        let named = |place: &Place, name| matches!(place, Place::At(n) if svg_name(*n) == Some(name));
        let (markers, others): (Vec<_>, Vec<_>) = entered.into_iter().partition(|place| named(place, "marker"));
        let depth = |places: &[Place<'a, 'i>]| places.iter().map(|place| self.own_depth(*place)).fold(0, usize::saturating_add);
        let times = 1 + markers.len() + usize::from(others.iter().any(|place| named(place, "clipPath")));
        // Through the markers of the circle to an element that takes a context paint. A paint is converted
        // outside the markers, but held under that element: each pattern of the circle, and what the
        // circle leads to, can come after such a way.
        let to_taken = if taken > 0 { depth(&markers).saturating_add(taken) } else { 0 };
        let patterns = others.iter().filter(|place| named(place, "pattern")).count();
        let turns = if painted.is_some() { 1 + patterns.saturating_mul(times) } else { 0 };
        let linked =
            depth(&markers).saturating_add(depth(&others).saturating_mul(times)).saturating_add(to_taken.saturating_mul(turns)).saturating_add(after);
        let paint = painted.map_or(0, |own: usize| own.saturating_add(linked));
        let deep = |place: &Place<'a, 'i>| {
            let own = self.own_depth(*place);
            let taken = if taken > 0 { own.saturating_add(to_taken) } else { 0 };
            Deep { whole: own.saturating_add(linked), linked, taken, paint }
        };
        circle.iter().map(deep).collect()
    }

    /// How deep a place goes that no way leads back to, by its `steps`.
    fn single(&self, place: Place<'a, 'i>, steps: &[Step<'a, 'i>], deep: &HashMap<Place<'a, 'i>, Deep>) -> Deep {
        let beyond = |step: &Step<'a, 'i>| deep.get(&step.to).copied().unwrap_or_default();
        let taken = steps.iter().map(|step| Self::taken_by(place, step, beyond(step))).fold(self.taken_at(place), usize::max);
        let mut found = Deep { whole: self.own_depth(place), linked: 0, taken, paint: 0 };
        // How deep a paint goes in a marker of this place, or of the elements around it, or in what clips,
        // masks or filters it.
        let mut by_marker = 0;
        for step in steps {
            let beyond = beyond(step);
            if step.by == By::Paint {
                found.paint = found.paint.max(beyond.whole);
            } else if step.by.keeps_paints() {
                found.paint = found.paint.max(beyond.paint);
            }
            if matches!(step.by, By::Marker | By::PaintsAround | By::UseLinksAround) {
                by_marker = by_marker.max(Self::taken_by(place, step, beyond));
            }
            // An element inside, or in a marker drawn inside, may take a paint of this one.
            let paints = matches!(place, Place::At(_)) && matches!(step.by, By::Paint | By::PaintsAround);
            let levels = if paints { step.levels.max(taken) } else { step.levels };
            found.whole = found.whole.max(levels.saturating_add(beyond.whole));
            found.linked = found.linked.max(if step.by.follows_link() { beyond.whole } else { beyond.linked });
        }
        // The marker's line can be anywhere inside, with a paint of its own.
        if by_marker > 0 && found.paint > 0 {
            found.whole = found.whole.max(by_marker.saturating_add(found.paint));
        }
        found
    }

    /// How deep the context paints go that patterns, masks and filters could take and keep, under
    /// everything `deep` holds: 0 when none takes one.
    ///
    /// The pattern taken can hold one that took another, and so on. usvg converts each once, so all
    /// that could be taken and lead on to another count once each, and then the deepest of the rest
    /// that could be taken.
    fn taken_and_kept(&self, deep: &HashMap<Place<'a, 'i>, Deep>) -> usize {
        let gives = !self.shown.is_empty() || self.links.values().any(|l| !l.markers.is_empty());
        if !gives || !self.links.values().any(|l| l.takes) || !self.linked.iter().any(|n| keeps_paint(*n)) {
            return 0;
        }
        // The steps from each place, and those to it.
        let (mut on, mut back) = (Steps::new(), Steps::new());
        for from in deep.keys() {
            for step in self.steps(*from) {
                on.entry(*from).or_default().push((step.to, step.by));
                back.entry(step.to).or_default().push((*from, step.by));
            }
        }
        // Art in what a `<use>` shows or is masked by, or a marker draws, takes the paint of that one.
        let taking = reached(&back, deep.keys().copied().filter(|place| self.taken_at(*place) > 0), |by| !by.gives_paint());
        // Only what is converted under a `<use>` or marked element has a paint to take.
        let shown = on.values().flatten().filter(|(_, by)| by.gives_paint()).map(|(to, _)| *to);
        let under = reached(&on, shown, |_| true);
        let keeps = |place: &Place<'a, 'i>| matches!(place, Place::At(n) if keeps_paint(*n)) && under.contains(place);
        let keeping: Vec<_> = taking.into_iter().filter(keeps).collect();
        if keeping.is_empty() {
            return 0;
        }
        let holding = reached(&back, keeping, |_| true);
        // Where a paint can be named that something leading there takes: by a `<use>` that shows it or
        // the elements the `<use>` is in, or by those a marker is for, which can be inside too.
        let givers = |of: By| back.iter().filter(|(to, _)| holding.contains(*to)).flat_map(|(_, from)| from).filter(move |(_, by)| *by == of);
        let marking = givers(By::Marker).chain(givers(By::UseLinksAround)).map(|(from, _)| *from);
        let marked = reached(&back, marking, |by| by == By::PaintsAround);
        let using = givers(By::Shown).map(|(from, _)| *from);
        let above = reached(&back, using.chain(marked.iter().copied()), By::keeps_paints);
        let mut naming = reached(&on, above, |by| by == By::PaintsAround);
        naming.extend(reached(&on, marked, By::keeps_paints));
        let named = naming.iter().filter_map(|place| on.get(place)).flatten().filter(|(_, by)| *by == By::Paint);
        let given: HashSet<_> = named.map(|(to, _)| *to).collect();
        let (mut all, mut deepest) = (0usize, 0);
        for place in given {
            let whole = deep.get(&place).map_or(0, |d| d.whole);
            if holding.contains(&place) {
                all = all.saturating_add(whole);
            } else {
                deepest = deepest.max(whole);
            }
        }
        all.saturating_add(deepest)
    }
}

/// Is `n` an element usvg converts once, with any context paint its art took then?
fn keeps_paint(n: XNode) -> bool {
    matches!(svg_name(n), Some("pattern" | "mask" | "filter"))
}

/// The steps between places: the places at the other end of each one's, with what they follow.
type Steps<'a, 'i> = HashMap<Place<'a, 'i>, Vec<(Place<'a, 'i>, By)>>;

/// The places reached from `first`, those included, by the `steps` that `by` picks.
fn reached<'a, 'i>(steps: &Steps<'a, 'i>, first: impl IntoIterator<Item = Place<'a, 'i>>, by: impl Fn(By) -> bool) -> HashSet<Place<'a, 'i>> {
    let mut found: HashSet<_> = first.into_iter().collect();
    let mut todo: Vec<_> = found.iter().copied().collect();
    while let Some(place) = todo.pop() {
        for (next, _) in steps.get(&place).into_iter().flatten().filter(|(_, step)| by(*step)) {
            if found.insert(*next) {
                todo.push(*next);
            }
        }
    }
    found
}

/// A place on the way being followed.
struct Visit<'a, 'i> {
    place: Place<'a, 'i>,
    steps: Vec<Step<'a, 'i>>,
    /// The steps taken so far.
    taken: usize,
    /// When it was found, counted in places.
    found: usize,
    /// The first place found that it leads back to.
    first: usize,
}

/// The deepest a way through `xml` goes from its root (the root alone is 1), with each element of
/// `wrapped` in one more element. As deep as can be when its rules can't all be matched
/// ([`Tree::of`]). Without recursion.
pub(super) fn deepest(xml: &roxmltree::Document, wrapped: &HashSet<roxmltree::NodeId>) -> usize {
    let Some(tree) = Tree::of(xml, wrapped) else { return usize::MAX };
    let root = Place::At(xml.root_element());
    if tree.links.is_empty() {
        return tree.own_depth(root);
    }
    // Tarjan's strongly connected components: the places that lead to one another are measured
    // together, once everything they lead to has been.
    let mut deep: HashMap<Place, Deep> = HashMap::new();
    let mut found = HashMap::from([(root, 0)]);
    let mut open = vec![root];
    let mut way = vec![Visit { place: root, steps: tree.steps(root), taken: 0, found: 0, first: 0 }];
    while let Some(visit) = way.last_mut() {
        if let Some(to) = visit.steps.get(visit.taken).map(|step| step.to) {
            visit.taken += 1;
            match found.get(&to) {
                None => {
                    let at = found.len();
                    found.insert(to, at);
                    open.push(to);
                    way.push(Visit { place: to, steps: tree.steps(to), taken: 0, found: at, first: at });
                }
                Some(at) if !deep.contains_key(&to) => visit.first = visit.first.min(*at),
                Some(_) => {}
            }
            continue;
        }
        let Some(done) = way.pop() else { break };
        if let Some(from) = way.last_mut() {
            from.first = from.first.min(done.first);
        }
        if done.first < done.found {
            continue;
        }
        let circle = open.split_off(open.iter().rposition(|place| *place == done.place).unwrap_or(0));
        if circle.len() == 1 && !done.steps.iter().any(|step| step.to == done.place) {
            deep.insert(done.place, tree.single(done.place, &done.steps, &deep));
        } else {
            let measured = tree.circle(&circle, &deep);
            deep.extend(circle.into_iter().zip(measured));
        }
    }
    deep.get(&root).map_or(0, |d| d.whole).saturating_add(tree.taken_and_kept(&deep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_ELEMENT_DEPTH;

    /// How deep an SVG holding `body` goes, its root included.
    fn depth(body: &str) -> usize {
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{body}</svg>"#);
        deepest(&roxmltree::Document::parse(&text).unwrap(), &HashSet::new())
    }

    /// `n` groups in one another around `inside`.
    fn groups(n: usize, inside: &str) -> String {
        format!("{}{inside}{}", "<g>".repeat(n), "</g>".repeat(n))
    }

    /// `n` clip paths, each clipped by the next, the last one by `last`: the first is `{id}0`.
    fn clips(id: &str, n: usize, last: &str) -> String {
        let next = |i: usize| if i + 1 == n { last.to_string() } else { format!("{id}{}", i + 1) };
        (0..n).map(|i| format!("<clipPath id='{id}{i}' clip-path='url(#{})'/>", next(i))).collect()
    }

    #[test]
    fn a_way_counts_every_element_and_link_on_it() {
        assert_eq!(depth(""), 1);
        assert_eq!(depth(&groups(5, "<rect/>")), 7);
        // The rectangle, then the clip paths.
        assert_eq!(depth(&format!("{}<rect clip-path='url(#c0)'/>", clips("c", 4, "none"))), 2 + 4);
        // A paint is converted at the deepest element inside: the group, the two in it, the rectangle.
        assert_eq!(depth(&format!("<pattern id='p'><rect/></pattern><g fill='url(#p)'>{}</g>", groups(2, "<rect/>"))), 1 + 4 + 2);
        // One paint in another's art is one of them at a time.
        assert_eq!(depth("<pattern id='p'><rect/></pattern><g fill='url(#p)'><g fill='url(#p)'><rect/></g></g>"), 1 + 3 + 2);
    }

    /// Two clip paths clip each other, and one leads on to a deep chain. Another deep chain leads to
    /// the other one, so the way through both chains passes the circle.
    #[test]
    fn a_circle_hides_no_way_through_it() {
        let file = |n: usize, objects: [&str; 2]| {
            let circle = "<clipPath id='a' clip-path='url(#b)'/><clipPath id='b' clip-path='url(#a)'><g clip-path='url(#after0)'/></clipPath>";
            let object = |id: &str| format!("<rect clip-path='url(#{id})'/>");
            format!("{circle}{}{}{}{}", clips("before", n, "a"), clips("after", n, "none"), object(objects[0]), object(objects[1]))
        };
        // Whichever object is measured first.
        for objects in [["b", "before0"], ["before0", "b"]] {
            assert!(depth(&file(3, objects)) <= 34, "{}", depth(&file(3, objects)));
            let n = MAX_ELEMENT_DEPTH * 3 / 5;
            assert!(depth(&file(n, objects)) >= 2 * n, "{}", depth(&file(n, objects)));
        }
    }

    /// Three markers each show the group whose path has all three: usvg draws each inside the others.
    #[test]
    fn a_group_drawn_in_markers_inside_one_another_counts_each_time() {
        let markers: String = (0..3).map(|i| format!("<marker id='m{i}'><use href='#g'/></marker>")).collect();
        let path = "<path marker-start='url(#m0)' marker-mid='url(#m1)' marker-end='url(#m2)'/>";
        let deep = MAX_ELEMENT_DEPTH / 3;
        let found = depth(&format!("{markers}<g id='g'>{}</g>", groups(deep, path)));
        assert!(found > 4 * deep, "{found}");
    }

    /// An element that goes in another one adds a level each time a way passes it: once where it stands, and
    /// once in each marker that shows it inside the others.
    #[test]
    fn a_wrapped_element_counts_each_time_a_way_passes_it() {
        let added = |body: &str| {
            let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{body}</svg>"#);
            let xml = roxmltree::Document::parse(&text).unwrap();
            let wrapped: HashSet<_> = xml.descendants().filter(|n| n.attribute("class") == Some("w")).map(|n| n.id()).collect();
            deepest(&xml, &wrapped) - deepest(&xml, &HashSet::new())
        };
        assert_eq!(added("<g class='w'><rect/></g><rect class='w'/>"), 1);
        assert_eq!(added("<g class='w'><use href='#x'/></g><defs><g id='x'><g class='w'><rect/></g></g></defs>"), 2);
        let markers: String = (0..3).map(|i| format!("<marker id='m{i}'><use href='#g'/></marker>")).collect();
        let path = "<path marker-start='url(#m0)' marker-mid='url(#m1)' marker-end='url(#m2)'/>";
        assert!(added(&format!("{markers}<g id='g'><g class='w'>{path}</g></g>")) >= 3);
    }

    /// Two patterns are filled with each other, and one leads on to the next two. usvg drops only the
    /// link from the second back to the first.
    #[test]
    fn a_chain_of_patterns_that_use_each_other_counts_every_pair() {
        let file = |n: usize| {
            let pairs: String = (0..n)
                .map(|i| {
                    format!(
                        "<pattern id='a{i}'><rect fill='url(#b{i})'/></pattern>\
                         <pattern id='b{i}'><rect fill='url(#a{i})'/><rect fill='url(#a{})'/></pattern>",
                        i + 1
                    )
                })
                .collect();
            // The rectangle first, as usvg converts it before anything else uses a pattern.
            format!("<rect fill='url(#a0)'/>{pairs}")
        };
        assert!(depth(&file(3)) <= 34, "{}", depth(&file(3)));
        for n in [MAX_ELEMENT_DEPTH / 4, 1000] {
            // A pattern and its rectangle, twice a pair.
            assert!(depth(&file(n)) >= 2 + 4 * n, "{n}: {}", depth(&file(n)));
        }
    }

    /// The tree usvg makes holds each pattern in the one that takes it as a context paint. Neither the
    /// patterns nor what uses them are too deep without it.
    #[test]
    fn a_pattern_taken_as_a_context_paint_counts_under_what_takes_it() {
        let n = MAX_ELEMENT_DEPTH / 12;
        let leaf = |set: &str| format!("<rect {set}/>");
        let both = |i: usize| format!("fill='url(#p{i})' stroke='url(#p{i})'");
        let patterns = |set: &str| -> String { (0..n).map(|i| format!("<pattern id='p{i}'>{}</pattern>", groups(n, &leaf(set)))).collect() };
        // `<use>`s in one another, each filled with a pattern that takes the fill of the one around it.
        let nested = |set: &str| {
            let uses: String = (0..n).map(|i| format!("<g id='u{i}'><use href='#u{}' {}/></g>", i + 1, both(i))).collect();
            format!("<defs>{}{uses}<g id='u{n}'><rect fill='context-fill'/></g></defs><use href='#u0'/>", patterns(set))
        };
        // Beside one another: each pattern has kept the one before when the next takes it.
        let beside = |set: &str| {
            let shown: String = (1..n).map(|i| format!("<g id='s{i}'><use href='#r' {}/></g>", both(i))).collect();
            let uses: String = (1..n).map(|i| format!("<use href='#s{i}' {}/>", both(i - 1))).collect();
            format!("<defs>{}{shown}<g id='r'><rect/></g></defs>{uses}", patterns(set))
        };
        // Masks keep the pattern they took, and each is in the pattern the next one takes.
        let masks = |set: &str| -> String {
            let art = groups(n, &leaf(set));
            let mask =
                |i: usize| format!("<mask id='m{i}' maskUnits='userSpaceOnUse'>{art}</mask><pattern id='p{i}'><rect mask='url(#m{i})'/></pattern>");
            (0..n).map(mask).collect()
        };
        let masked = |set: &str| {
            let masks = masks(set);
            let shown: String = (1..n).map(|i| format!("<g id='s{i}'><rect mask='url(#m{i})'/></g>")).collect();
            let uses: String = (1..n).map(|i| format!("<use href='#s{i}' {}/>", both(i - 1))).collect();
            format!("<defs>{masks}{shown}</defs>{uses}")
        };
        // The masks are of the `<use>`s themselves, or taken from groups around them.
        let used = |set: &str| {
            let uses: String = (1..n).map(|i| format!("<use href='#r' {} mask='url(#m{i})'/>", both(i - 1))).collect();
            format!("<defs>{}<g id='r'><rect/></g></defs>{uses}", masks(set))
        };
        let inherited = |set: &str| {
            let uses: String = (1..n).map(|i| format!("<g mask='url(#m{i})'><use href='#r' {} mask='inherit'/></g>", both(i - 1))).collect();
            format!("<defs>{}<g id='r'><rect/></g></defs>{uses}", masks(set))
        };
        // A marker takes the paint of its line deep inside, and each line is in the pattern of the last.
        let marked = |set: &str| {
            let line = |i: usize| format!("<path {} marker-start='url(#m)'/>", both(i));
            let lines: String = (0..n).map(|i| format!("<pattern id='p{i}'>{}</pattern>", line(i + 1))).collect();
            format!("<marker id='m'>{}</marker>{lines}{}", groups(n, &leaf(set)), line(0))
        };
        // The marker is set on a group, and the paint on the line inside.
        let grouped = |set: &str| {
            let line = |i: usize| format!("<g marker-start='url(#m)'><path {}/></g>", both(i));
            let lines: String = (0..n).map(|i| format!("<pattern id='p{i}'>{}</pattern>", line(i + 1))).collect();
            format!("<marker id='m'>{}</marker>{lines}{}", groups(n, &leaf(set)), line(0))
        };
        type File<'f> = (&'f str, &'f dyn Fn(&str) -> String);
        let files: [File; 7] = [
            ("nested", &nested),
            ("beside", &beside),
            ("masked", &masked),
            ("used", &used),
            ("inherited", &inherited),
            ("marked", &marked),
            ("grouped", &grouped),
        ];
        for (name, file) in files {
            let without = depth(&file("fill='red'"));
            assert!(without <= MAX_ELEMENT_DEPTH, "{name}: {without}");
            for set in ["fill='context-fill'", "stroke='context-stroke'", "style='fill: context-stroke'"] {
                let taken = depth(&file(set));
                assert!(taken > n * n, "{name} {set}: {taken}");
            }
            let by_rule = format!("<style>.c {{ stroke: context-fill }}</style>{}", file("class='c'"));
            assert!(depth(&by_rule) > n * n, "{name}: {}", depth(&by_rule));
        }
        // From the elements around the patterns.
        let around = format!("<g fill='context-fill'>{}</g>", nested(""));
        assert!(depth(&around) > n * n, "{}", depth(&around));
    }

    /// Arrowheads in the color of their line, on lines hatched with hundreds of patterns, and icons in
    /// the colors of what shows them: the patterns don't take paints, so they don't count together.
    #[test]
    fn arrowheads_and_icons_beside_hatches_stay_shallow() {
        let many = 300;
        let arrow = "<marker id='a'><path fill='context-stroke'/></marker>";
        let hatches: String = (0..many).map(|i| format!("<pattern id='h{i}'><path stroke='red'/></pattern>")).collect();
        let lines: String = (0..many).map(|i| format!("<g><path stroke='url(#h{i})' marker-end='url(#a)'/></g>")).collect();
        let hatched = format!("<defs>{arrow}{hatches}</defs>{lines}");
        // The hatches' own lines have arrowheads.
        let pointed: String = (0..many).map(|i| format!("<pattern id='h{i}'><path stroke='red' marker-end='url(#a)'/></pattern>")).collect();
        let pointed = format!("<defs>{arrow}{pointed}</defs>{lines}");
        // The icon has a mask that takes the color too.
        let icon = "<mask id='m'><path fill='context-fill'/></mask><symbol id='i'><path fill='context-fill' mask='url(#m)'/></symbol>";
        let uses: String = (0..many).map(|i| format!("<use href='#i' fill='url(#h{i})'/>")).collect();
        let icons = format!("<defs>{icon}{hatches}</defs>{uses}");
        // The tiles show the icon too, but nothing takes a tile.
        let tiles: String = (0..many)
            .map(|i| format!("<pattern id='t{i}'><use href='#i' fill='red'/></pattern>"))
            .chain((0..many).map(|i| format!("<rect fill='url(#t{i})'/>")))
            .collect();
        let tiled = format!("<defs>{icon}</defs>{tiles}");
        // The arrowhead and the hatch are in the group that uses both.
        let grouped = format!("<g fill='url(#h0)' marker-end='url(#a)'><defs>{arrow}{hatches}</defs><path/></g>");
        // Three arrowheads in the group that uses them, with no hatch to take.
        let heads: String = ["a", "b", "c"].iter().map(|id| format!("<marker id='{id}'><g><path fill='context-stroke'/></g></marker>")).collect();
        let headed = format!("<g marker-start='url(#a)' marker-mid='url(#b)' marker-end='url(#c)'>{heads}<path stroke='red'/></g>");
        // The root, the group with what it holds, a marker, and the three once around.
        assert!(depth(&headed) <= 1 + 4 + 3 + 3 * 3, "{}", depth(&headed));
        // Hatches in the color of what shows them, on icons with a hatched border of their own.
        let tinted: String = (0..many).map(|i| format!("<pattern id='h{i}'><path stroke='context-fill'/></pattern>")).collect();
        let bordered = "<g id='i'><rect fill='context-fill' stroke='url(#h0)'/></g>";
        let tinted = format!("<defs>{tinted}{bordered}</defs>{uses}");
        // An id only looks like a context paint.
        let named: String = (0..many).map(|i| format!("<pattern id='h{i}'><rect fill='url(#context-fill)'/></pattern>")).collect();
        let shown: String = (0..many).map(|i| format!("<use href='#r' fill='url(#h{i})'/>")).collect();
        let named = format!("<defs><linearGradient id='context-fill'/>{named}<g id='r'><rect fill='url(#h0)'/></g></defs>{shown}");
        for body in [hatched, pointed, icons, tiled, grouped, tinted, named] {
            // The least the limit is on any platform.
            assert!(depth(&body) <= 34, "{} {}", depth(&body), &body[..60]);
        }
    }

    #[test]
    fn an_id_with_a_quote_in_it_leads_somewhere_only_in_a_filter() {
        for (tag, property) in [
            ("clipPath", "clip-path"),
            ("mask", "mask"),
            ("pattern", "fill"),
            ("pattern", "stroke"),
            ("marker", "marker"),
            ("marker", "marker-end"),
            ("filter", "filter"),
        ] {
            let linked = format!("<{tag} id=\"it's\">{}</{tag}>", groups(5, "<rect/>"));
            let alone = depth(&linked);
            // The rectangle that names the element comes on top of it.
            let found = alone + usize::from(tag == "filter");
            for set in [format!("{property}=\"url(#it's)\""), format!("style=\"{property}: url(#it's)\"")] {
                assert_eq!(depth(&format!("{linked}<rect {set}/>")), found, "{set}");
            }
            // In quotes of the other kind.
            if tag != "filter" {
                assert_eq!(depth(&format!("{linked}<rect {property}='url(\"#it&apos;s\")'/>")), alone, "{property}");
            }
        }
    }

    #[test]
    fn a_link_taken_with_inherit_counts_under_the_elements_between() {
        let half = MAX_ELEMENT_DEPTH / 2;
        for (tag, property) in [("clipPath", "clip-path"), ("mask", "mask"), ("filter", "filter")] {
            let linked = format!("<{tag} id='l'>{}</{tag}>", groups(half, "<rect/>"));
            let nest = |set: &str| format!("{}<rect/>{}", format!("<g {set}>").repeat(half), "</g>".repeat(half));
            let art = |set: &str| format!("{linked}<g {property}='url(#l)'>{}</g>", nest(set));
            assert!(depth(&art("")) <= MAX_ELEMENT_DEPTH, "{property}");
            let inherit = format!("{property}='inherit'");
            assert!(depth(&art(&inherit)) > MAX_ELEMENT_DEPTH, "{property}");
            assert!(depth(&art(&format!("style='{property}: inherit'"))) > MAX_ELEMENT_DEPTH, "{property}");
            let sheet = format!("<style>.i {{ {property}: inherit }}</style>{}", art("class='i'"));
            assert!(depth(&sheet) > MAX_ELEMENT_DEPTH, "{property}");
            // From a `<use>`, by what it shows.
            let shown = format!("{linked}<defs><g id='s' {inherit}>{}</g></defs><use href='#s' {property}='url(#l)'/>", nest(&inherit));
            assert!(depth(&shown) > MAX_ELEMENT_DEPTH, "{property}");
            // From the elements a linked one stands in.
            for around in ["g", "linearGradient"] {
                let chain: String = (0..half)
                    .map(|i| format!("<{around} {property}='url(#n{})'><{tag} id='n{i}' {inherit}><g/><g/></{tag}></{around}>", i + 1))
                    .collect();
                let last = format!("<{tag} id='n{half}'>{}</{tag}>", groups(half, "<rect/>"));
                assert!(depth(&format!("{chain}{last}<rect {property}='url(#n0)'/>")) > MAX_ELEMENT_DEPTH, "{around} {property}");
            }
        }
    }

    /// Each declaration leads to a chain in usvg, or would with another order of the same rules. Neither
    /// the chain nor the art is too deep alone: the chain under the art's last object is.
    #[test]
    fn links_count_whichever_declaration_wins() {
        let half = MAX_ELEMENT_DEPTH / 2;
        let links = format!(
            "{}<clipPath id='x/**/' clip-path='url(#c0)'/><filter id='f'><feImage href='#d'/></filter><g id='d'>{}</g>",
            clips("c", half, "none"),
            groups(half - 1, "<rect/>")
        );
        let art = |sheet: &str, style: &str| {
            let objects = groups(half, &format!("<g/><rect class='a' style='{style}'/>"));
            depth(&format!("<style>{sheet}</style>{links}{objects}"))
        };
        let shallow = art("", "");
        assert!(shallow <= MAX_ELEMENT_DEPTH, "{shallow}");
        // Rules for other elements lead nowhere.
        assert_eq!(art(".b { clip-path: url(#c0) } g > g + g { clip-path: url(#c0) }", ""), shallow);
        for (sheet, style) in [
            // The first `!important` wins, and one in a sheet over one in a `style`.
            (".a { clip-path: url(#c0) !important } .a { clip-path: none !important }", ""),
            (".a { clip-path: url(#c0) !important }", "clip-path: none !important"),
            // Among rules of one element, the more specific one or the later one.
            (".a { clip-path: none } rect.a { clip-path: url(#c0) }", ""),
            ("rect.a { clip-path: url(#c0) } .a { clip-path: none }", ""),
            // What is in `url()` is no comment.
            (".a { clip-path: url(#x/**/) }", ""),
            // usvg follows the links of a filter list as it reads it, up to what it can't read: here a
            // `var()` that names no custom property.
            (".a { filter: url(#f) var(none) }", ""),
            ("", "clip-path: url(#c0); clip-path: none"),
            // Selectors.
            ("g + rect { clip-path: url(#c0) }", ""),
            ("rect:first-child, [class|='a'] { clip-path: url(#c0) }", ""),
        ] {
            assert!(art(sheet, style) > MAX_ELEMENT_DEPTH, "{sheet} {style}");
        }
    }

    /// What a pattern holds is painted with the paint of the element the pattern stands in, one usvg
    /// draws or not, although the object filled with the pattern stands elsewhere.
    #[test]
    fn a_linked_element_takes_the_paints_around_it() {
        for around in ["g", "defs", "linearGradient", "stop"] {
            let file = |n: usize| {
                let patterns: String =
                    (0..n).map(|i| format!("<{around} fill='url(#p{})'><pattern id='p{i}'><rect/></pattern></{around}>", i + 1)).collect();
                format!("{patterns}<rect fill='url(#p0)'/>")
            };
            assert_eq!(depth(&file(4)), 2 + 2 * 4, "{around}");
            assert!(depth(&file(MAX_ELEMENT_DEPTH)) > 2 * MAX_ELEMENT_DEPTH, "{around}");
        }
    }

    /// usvg reads no `<use>` in a text, and `budget` doesn't measure what one there names. It reads one
    /// in a part of a text that another `<use>` shows.
    #[test]
    fn a_use_in_a_text_shows_nothing() {
        let shown = format!("<defs><g id='d'>{}</g></defs>", groups(10, "<rect/>"));
        let text = |id: &str| format!("{shown}{}", groups(20, &format!("<text><tspan id='{id}'><use href='#d'/></tspan></text>")));
        assert_eq!(depth(&text("t")), 1 + 20 + 3);
        let outside = groups(20, "<use href='#t'/>");
        assert_eq!(depth(&format!("{}{outside}", text("t"))), 1 + 20 + 3 + 12);
    }

    /// Files as apps write them stay far within the depth, also with links that lead back and with
    /// hundreds of linked elements beside one another.
    #[test]
    fn ordinary_files_with_many_links_stay_shallow() {
        let many = 300;
        // Every object has a class of its own, for a paint, a mask, a clip path and a filter of its own.
        let classes: String = (0..many).map(|i| format!(".c{i}{{fill:url(#p{i});mask:url(#m{i});clip-path:url(#k{i});filter:url(#f{i})}}")).collect();
        let defs: String = (0..many)
            .map(|i| {
                format!(
                    "<pattern id='p{i}'><rect/></pattern><mask id='m{i}'><rect/></mask><clipPath id='k{i}'><rect/></clipPath>\
                     <filter id='f{i}'><feFlood/></filter>"
                )
            })
            .collect();
        let art: String = (0..many).map(|i| format!("<g class='c{i}'><rect class='c{i}'/></g>")).collect();
        let classed = format!("<style>{classes}</style><defs>{defs}</defs>{art}");
        // An arrow on every line of a drawing whose markers stand in the group with the lines.
        let lines = "<path d='M0 0h1' marker-start='url(#a)' marker-end='url(#b)'/>".repeat(many);
        let arrows =
            format!("<g marker-end='url(#a)'><marker id='a'><path d='M0 0h1'/></marker><marker id='b'><path d='M0 0h1'/></marker>{lines}</g>");
        // Sections that link to one another and back to the top.
        let sections: String =
            (0..many).map(|i| format!("<g id='s{i}'><a href='#top'><text>up</text></a><a href='#s{}'><text>on</text></a></g>", i + 1)).collect();
        let linked = format!("<g id='top'>{sections}</g>");
        // Everything filled with a pattern, the pattern's own art included.
        let filled = format!("<g fill='url(#w)'><defs><pattern id='w'><rect/></pattern>{defs}</defs>{art}</g>");
        for body in [classed, arrows, linked, filled] {
            // The least the limit is on any platform.
            assert!(depth(&body) <= 34, "{} {}", depth(&body), &body[..60]);
        }
    }
}
