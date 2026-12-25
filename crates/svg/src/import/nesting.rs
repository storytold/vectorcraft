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

use std::collections::{HashMap, HashSet};

use craft_svg::tree::usvg::roxmltree;

use super::budget::{Measure, Shows, is_part, svg_name};
use super::css::XNode;
use super::depth::{by_id, urls};

/// Properties whose value an element's descendants use too: what they name is converted at each
/// descendant, under everything between.
const PAINTS: [&str; 6] = ["fill", "stroke", "marker", "marker-start", "marker-mid", "marker-end"];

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
    /// What [`GROUP_LINKS`] and a followed `href` name.
    own: Vec<XNode<'a, 'i>>,
    /// One of [`GROUP_LINKS`] could be the parent's.
    inherits: bool,
}

impl<'a, 'i> Links<'a, 'i> {
    /// Adds what property `name` leads to with `value`.
    fn add(&mut self, name: &str, value: &str, ids: &HashMap<&'a str, XNode<'a, 'i>>) {
        let into = if PAINTS.contains(&name) {
            &mut self.paints
        } else if GROUP_LINKS.contains(&name) {
            self.inherits |= value == "inherit";
            &mut self.own
        } else {
            return;
        };
        // usvg reads no link whose id has a quote in it, except in a `filter` list.
        let read = |id: &&str| name == "filter" || !id.contains(['"', '\'']);
        into.extend(urls(value).filter(read).filter_map(|id| ids.get(id)));
    }
}

/// Could declaration `d` lead somewhere? Most rules set colors, and needn't be matched.
fn sets_link(d: &simplecss::Declaration) -> bool {
    let group = GROUP_LINKS.contains(&d.name);
    (group || PAINTS.contains(&d.name)) && (d.value.contains("url") || group && d.value == "inherit")
}

/// The links of element `n`: `rules` are the style sheets' rules in `sheets` that set any.
fn links_of<'a, 'i>(
    n: XNode<'a, 'i>,
    sheets: &Measure<'a, 'i>,
    rules: &[&simplecss::Rule<'a>],
    ids: &HashMap<&'a str, XNode<'a, 'i>>,
) -> Links<'a, 'i> {
    let mut links = Links::default();
    let name = svg_name(n).unwrap_or_default();
    if FOLLOWED.contains(&name) {
        let hrefs = n.attributes().filter(|a| a.name() == "href").filter_map(|a| svgtypes::IRI::from_str(a.value()).ok());
        links.own.extend(hrefs.filter_map(|iri| ids.get(iri.0)));
    }
    // Those of a gradient too: usvg doesn't use them for it, but what it holds can take them over.
    for a in n.attributes() {
        links.add(a.name(), a.value(), ids);
    }
    let declared = rules.iter().filter(|rule| sheets.applies(rule, n)).flat_map(|rule| rule.declarations.iter().copied());
    for d in declared.chain(n.attribute("style").into_iter().flat_map(simplecss::DeclarationTokenizer::from)) {
        links.add(d.name, d.value, ids);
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

/// A step from one place to another, down `levels` elements.
struct Step<'a, 'i> {
    to: Place<'a, 'i>,
    levels: usize,
    /// It follows a link, to the element of the SVG itself and not to a copy a `<use>` shows.
    follows_link: bool,
}

/// How deep the ways from a place go.
#[derive(Clone, Copy, Default)]
struct Deep {
    /// All of them, the place itself included.
    whole: usize,
    /// Those after the first link they follow.
    linked: usize,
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
    depths: HashMap<XNode<'a, 'i>, usize>,
}

impl<'a, 'i> Tree<'a, 'i> {
    /// `None` when matching the rules takes more tests than `budget` allows.
    fn of(xml: &'a roxmltree::Document<'i>) -> Option<Self> {
        let sheets = Measure::new(xml);
        let rules = sheets.rules_setting(sets_link);
        let ids = by_id(xml);
        let mut tree = Tree { shown: HashMap::new(), links: HashMap::new(), linked: HashSet::new(), depths: HashMap::new() };
        let mut seen = HashSet::new();
        // Each with whether it is in a text, where usvg reads no `<use>`: `budget` hasn't measured
        // what one there names. A `<use>` can show a part of a text outside it.
        let mut todo = vec![(xml.root_element(), false)];
        while let Some((n, in_text)) = todo.pop() {
            if !seen.insert((n, in_text)) {
                continue;
            }
            let links = links_of(n, &sheets, &rules, &ids);
            tree.linked.extend(links.paints.iter().chain(&links.own));
            if links.inherits || !(links.paints.is_empty() && links.own.is_empty()) {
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
        let mut entered = HashSet::new();
        // Each element with whether all it holds has been measured.
        let mut todo = vec![(root, false)];
        while let Some((n, measured)) = todo.pop() {
            if measured {
                let deepest = self.parts(n).map(|c| self.depth(c)).max().unwrap_or(0);
                self.depths.insert(n, 1 + deepest);
            } else if entered.insert(n) {
                todo.push((n, true));
                todo.extend(self.parts(n).map(|c| (c, false)));
            }
        }
    }

    fn depth(&self, n: XNode<'a, 'i>) -> usize {
        self.depths.get(&n).copied().unwrap_or(0)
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

    /// The steps a way can take from `place`.
    fn steps(&self, place: Place<'a, 'i>) -> Vec<Step<'a, 'i>> {
        let follow = |to: &[XNode<'a, 'i>], levels: usize| -> Vec<Step<'a, 'i>> {
            to.iter().map(|t| Step { to: Place::At(*t), levels, follows_link: true }).collect()
        };
        let to = |to, levels| Step { to, levels, follows_link: false };
        match place {
            Place::At(n) => {
                let depth = self.depth(n);
                let mut steps: Vec<_> = self.parts(n).map(|c| to(Place::At(c), 1)).collect();
                if let Some(links) = self.links.get(&n) {
                    steps.extend(follow(&links.paints, depth));
                    let taken = self.parts(n).any(|c| self.inherits(c));
                    steps.extend(follow(&links.own, if taken { depth } else { 1 }));
                }
                // Reached by a link: no way passes the elements around it.
                if self.linked.contains(&n)
                    && !matches!(svg_name(n), Some("linearGradient" | "radialGradient"))
                    && let Some(around) = n.parent_element()
                {
                    steps.push(to(Place::PaintsOf(around), depth));
                    steps.extend(self.inherits(n).then(|| to(Place::LinksOf(around), depth)));
                }
                steps
            }
            Place::PaintsOf(n) => {
                let mut steps = self.links.get(&n).map_or_else(Vec::new, |l| follow(&l.paints, 0));
                steps.extend(n.parent_element().map(|around| to(Place::PaintsOf(around), 0)));
                steps
            }
            Place::LinksOf(n) => {
                let mut steps = self.links.get(&n).map_or_else(Vec::new, |l| follow(&l.own, 0));
                steps.extend(n.parent_element().filter(|_| self.inherits(n)).map(|around| to(Place::LinksOf(around), 0)));
                steps
            }
        }
    }

    /// How deep the places of `circle` go, which all lead to one another: `deep` holds every other
    /// place they lead to.
    fn circle(&self, circle: &[Place<'a, 'i>], deep: &HashMap<Place<'a, 'i>, Deep>) -> Vec<Deep> {
        let inside: HashSet<_> = circle.iter().copied().collect();
        let mut entered = HashSet::new();
        let mut after = 0;
        for step in circle.iter().flat_map(|place| self.steps(*place)) {
            if !inside.contains(&step.to) {
                let beyond = deep.get(&step.to).copied().unwrap_or_default();
                after = after.max(if step.follows_link { beyond.whole } else { beyond.linked });
            } else if step.follows_link {
                entered.insert(step.to);
            }
        }
        let named = |place: &Place, name| matches!(place, Place::At(n) if svg_name(*n) == Some(name));
        let (markers, others): (Vec<_>, Vec<_>) = entered.into_iter().partition(|place| named(place, "marker"));
        let depth = |places: &[Place<'a, 'i>]| places.iter().map(|place| self.own_depth(*place)).fold(0, usize::saturating_add);
        let times = 1 + markers.len() + usize::from(others.iter().any(|place| named(place, "clipPath")));
        let linked = depth(&markers).saturating_add(depth(&others).saturating_mul(times)).saturating_add(after);
        circle.iter().map(|place| Deep { whole: self.own_depth(*place).saturating_add(linked), linked }).collect()
    }

    /// How deep a place goes that no way leads back to, by its `steps`.
    fn single(&self, place: Place<'a, 'i>, steps: &[Step<'a, 'i>], deep: &HashMap<Place<'a, 'i>, Deep>) -> Deep {
        let mut found = Deep { whole: self.own_depth(place), linked: 0 };
        for step in steps {
            let beyond = deep.get(&step.to).copied().unwrap_or_default();
            found.whole = found.whole.max(step.levels.saturating_add(beyond.whole));
            found.linked = found.linked.max(if step.follows_link { beyond.whole } else { beyond.linked });
        }
        found
    }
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

/// The deepest a way through `xml` goes from its root (the root alone is 1). As deep as can be when
/// its rules can't all be matched ([`Tree::of`]). Without recursion.
pub(super) fn deepest(xml: &roxmltree::Document) -> usize {
    let Some(tree) = Tree::of(xml) else { return usize::MAX };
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
    deep.get(&root).map_or(0, |d| d.whole)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_ELEMENT_DEPTH;

    /// How deep an SVG holding `body` goes, its root included.
    fn depth(body: &str) -> usize {
        let text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{body}</svg>"#);
        deepest(&roxmltree::Document::parse(&text).unwrap())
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
