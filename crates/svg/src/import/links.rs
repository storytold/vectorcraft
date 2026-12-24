//! Circles of `href` links between gradients, patterns or filters. One of these takes what it lacks
//! (stops, content, attributes) from the one it links to, and so on along the links. usvg follows
//! them until it is back at the element it started from (`HrefIter`,
//! `usvg-0.48.1/src/parser/svgtree/mod.rs:619`), so from an element that links into a circle it is
//! not part of (`a` → `b` → `c` → `b`) it never stops. Before usvg reads the SVG, one link of such a
//! circle is left out: the link of an element with stops or content of its own, or else the one that
//! closes the circle.
//!
//! These are the only links usvg follows from one element to the next this way. It reads `<use>`s (of
//! symbols too) within a depth limit, notes the markers it is inside, and takes one step from a
//! `<textPath>`, `<tref>` or `<feImage>`. `clip-path`, `mask`, `filter` and paints refer by `url()`,
//! not by `href`.

use std::collections::{HashMap, HashSet};

use craft_svg::tree::usvg::roxmltree;

use super::css::XNode;
use super::{Edits, budget};

/// The elements that take what they lack from the one they link to, by kind: usvg stops at a link
/// to another kind.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Gradient,
    Pattern,
    Filter,
}

/// An id, among the elements of one kind.
type Id<'a> = (Kind, &'a str);

/// The links of `xml` that lead from one gradient, pattern or filter to another, by the id they are
/// on, and those ids in document order. An id given to several elements has the links of each.
#[derive(Default)]
struct Links<'a, 'i> {
    of: HashMap<Id<'a>, Vec<(&'a str, roxmltree::Attribute<'a, 'i>)>>,
    order: Vec<Id<'a>>,
    /// The ids of the elements that have stops or content of their own.
    filled: HashSet<Id<'a>>,
}

impl<'a, 'i> Links<'a, 'i> {
    fn read(xml: &'a roxmltree::Document<'i>) -> Self {
        let mut links = Links::default();
        for n in elements(xml) {
            let kind = match budget::svg_name(n) {
                Some("linearGradient" | "radialGradient") => Kind::Gradient,
                Some("pattern") => Kind::Pattern,
                Some("filter") => Kind::Filter,
                _ => continue,
            };
            let (Some(id), Some((link, target))) = (id(n), budget::link(n)) else { continue };
            // usvg stops at a link of an element to itself.
            if id == target {
                continue;
            }
            let of = links.of.entry((kind, id)).or_default();
            if of.is_empty() {
                links.order.push((kind, id));
            }
            of.push((target, link));
            if n.children().any(|c| budget::is_part(&c) && (kind != Kind::Gradient || c.tag_name().name() == "stop")) {
                links.filled.insert((kind, id));
            }
        }
        links
    }

    /// The only link of `id`, by what it leads to.
    fn only(&self, id: Id<'a>) -> Option<Id<'a>> {
        match self.of.get(&id)?.as_slice() {
            [(target, _)] => Some((id.0, *target)),
            _ => None,
        }
    }

    /// The ids on circles of links with one link for each id. From one of them usvg goes around once.
    fn on_circles(&self) -> HashSet<Id<'a>> {
        let mut circles = HashSet::new();
        // The ids come to, each with the id the walk that came to it started from.
        let mut seen: HashMap<Id, Id> = HashMap::new();
        for &start in &self.order {
            let mut at = Some(start);
            while let Some(id) = at.filter(|id| !seen.contains_key(id)) {
                seen.insert(id, start);
                at = self.only(id);
            }
            // Back at an id of this walk: once around from it.
            let Some(entry) = at.filter(|id| seen.get(id) == Some(&start)) else { continue };
            let mut on = Some(entry);
            while let Some(id) = on.filter(|id| circles.insert(*id)) {
                on = self.only(id);
            }
        }
        circles
    }

    /// The links to leave out, so that usvg comes to an end from every id. Each link is followed once.
    fn closing(&self) -> Vec<roxmltree::Attribute<'a, 'i>> {
        let circles = self.on_circles();
        let mut closing = vec![];
        // The ids come to, each with whether it is on the way to where the walk is.
        let mut seen: HashMap<Id, bool> = HashMap::new();
        // Not from the circles themselves: one that nothing leads into stays, so each element of it
        // still takes what it lacks from the others.
        for &start in self.order.iter().filter(|id| !circles.contains(*id)) {
            if seen.contains_key(&start) {
                continue;
            }
            seen.insert(start, true);
            // The way there: each id with how many of its links were followed.
            let mut way = vec![(start, 0)];
            while let Some((id, followed)) = way.last_mut() {
                let Some(&(target, at)) = self.of.get(id).and_then(|of| of.get(*followed)) else {
                    seen.insert(*id, false);
                    way.pop();
                    continue;
                };
                *followed += 1;
                let to = (id.0, target);
                match seen.get(&to) {
                    // Each element of the circle still comes to its stops or content when the link that
                    // goes is on an element that has them.
                    Some(true) if circles.contains(&to) => {
                        let circle = way.iter().rev().map(|(id, _)| *id).take_while(|id| *id != to).chain([to]);
                        let link = circle.filter(|id| self.filled.contains(id)).find_map(|id| self.of.get(&id)?.first());
                        closing.push(link.map_or(at, |(_, at)| *at));
                    }
                    Some(true) => closing.push(at),
                    Some(false) => {}
                    None => {
                        seen.insert(to, true);
                        way.push((to, 0));
                    }
                }
            }
        }
        closing
    }
}

/// The elements of `xml` that usvg keeps with their ids, in document order. It skips an element it
/// doesn't read, and a `<style>`, with all they hold. Of what a `<text>` holds it keeps only text
/// elements, and of a `<use>` only what it shows, without the ids.
fn elements<'a, 'i>(xml: &'a roxmltree::Document<'i>) -> impl Iterator<Item = XNode<'a, 'i>> {
    let mut todo: Vec<_> = Some(xml.root_element()).filter(budget::is_part).into_iter().collect();
    std::iter::from_fn(move || {
        let n = todo.pop()?;
        if !matches!(budget::svg_name(n), Some("text" | "use")) {
            todo.extend(n.children().rev().filter(budget::is_part));
        }
        Some(n)
    })
}

/// The id of element `n`: usvg takes an `xml:id` for one too, and the first of several.
fn id<'a>(n: XNode<'a, '_>) -> Option<&'a str> {
    const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
    n.attributes()
        .find(|a| a.name() == "id" && matches!(a.namespace(), None | Some(super::SVG_NS | budget::XLINK_NS | XML_NS)))
        .map(|a| a.value())
        .filter(|id| !id.is_empty())
}

/// Leaves out a link of each circle in `xml` that usvg would follow without end.
pub(super) fn open_circles(xml: &roxmltree::Document, edits: &mut Edits) {
    for link in Links::read(xml).closing() {
        // An empty `href` still wins over an `xlink:href` beside it, which usvg doesn't read then.
        edits.set_value(link, "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</svg>"#)
    }

    /// `body` with a link of each circle left out.
    fn opened(body: &str) -> String {
        let svg = svg(body);
        let mut edits = Edits::default();
        open_circles(&roxmltree::Document::parse(&svg).unwrap(), &mut edits);
        edits.apply(&svg).into_owned()
    }

    #[test]
    fn a_circle_of_links_that_something_links_into_is_opened() {
        for tag in ["linearGradient", "radialGradient", "pattern", "filter"] {
            // Whichever of them is written first, the link back to where the circle is entered goes.
            let parts = |back: &str| {
                [format!("<{tag} id='a' href='#b'/>"), format!("<{tag} id='b' xlink:href=' #c '/>"), format!("<{tag} id='c' href='{back}'/>")]
            };
            let (before, after) = (parts("#b"), parts(""));
            for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
                let body = |parts: &[String; 3]| order.map(|i| parts[i].as_str()).concat();
                assert_eq!(opened(&body(&before)), svg(&body(&after)), "{tag} {order:?}");
            }
        }
        // The two kinds of gradient link to each other.
        let mixed = "<linearGradient id='a' href='#b'/><radialGradient id='b' href='#c'/><linearGradient id='c' href='#b'/>";
        assert_eq!(opened(mixed), svg(&mixed.replace("id='c' href='#b'", "id='c' href=''")));
        // The plain `href` is the one followed.
        let both = "<pattern id='a' href='#b'/><pattern id='b' href='#c'/><pattern id='c' xlink:href='#d' href='#b'/><pattern id='d'/>";
        assert_eq!(opened(both), svg(&both.replace("xlink:href='#d' href='#b'", "xlink:href='#d' href=''")));
        // An `xml:id` is an id.
        let xml_id = "<filter id='a' href='#b'/><filter xml:id='b' href='#c'/><filter id='c' href='#b'/>";
        assert_eq!(opened(xml_id), svg(&xml_id.replace("id='c' href='#b'", "id='c' href=''")));
    }

    /// The link left out is one of an element with stops or content: the others still come to them.
    #[test]
    fn a_circle_opens_after_its_stops_or_content() {
        for (tag, content) in [("linearGradient", "<stop/>"), ("pattern", "<rect/>"), ("filter", "<feBlend/>")] {
            // `d` leads into the circle too, and comes to `b` through `c`.
            let body = |b: &str| {
                format!("<{tag} id='a' href='#b'/><{tag} id='b' href='{b}'>{content}</{tag}><{tag} id='c' href='#b'/><{tag} id='d' href='#c'/>")
            };
            assert_eq!(opened(&body("#c")), svg(&body("")));
        }
        // usvg makes no stops or content of a `<title>` or a `<style>`.
        for tag in ["linearGradient", "pattern"] {
            let body = |c: &str| format!("<{tag} id='a' href='#b'/><{tag} id='b' href='#c'><title/><style/></{tag}><{tag} id='c' href='{c}'/>");
            assert_eq!(opened(&body("#b")), svg(&body("")));
        }
    }

    #[test]
    fn links_usvg_leaves_stay() {
        for body in [
            // A circle nothing links into, and an element that links to itself, linked to as well.
            "<pattern id='a' href='#b'/><pattern id='b' href='#c'/><pattern id='c' href='#a'/>",
            "<filter id='a' href='#b'/><filter id='b' href='#b'/>",
            // An id given twice, beside a circle nothing links into.
            "<pattern id='d' href='#t'/><pattern id='d' href='#t'/><filter id='b' href='#c'/><filter id='c' href='#b'/>",
            // Chains, two of them meeting, and a link to nothing.
            "<linearGradient id='a' href='#c'/><linearGradient id='b' href='#c'/><linearGradient id='c' href='#d'/><linearGradient id='d'/>",
            "<filter id='a' href='#b'/><filter id='b' href='#none'/>",
            // Through another kind, where usvg stops, and elements whose links aren't followed on.
            "<pattern id='a' href='#b'/><pattern id='b' href='#c'/><linearGradient id='c' href='#b'/>",
            "<use id='a' href='#b'/><use id='b' href='#c'/><use id='c' href='#b'/>",
        ] {
            assert_eq!(opened(body), svg(body));
        }
    }

    /// A link into a circle counts only when usvg keeps the element it is on.
    #[test]
    fn links_of_elements_usvg_skips_open_no_circle() {
        let held = |holder: &str, c: &str| {
            let tag = holder.split(' ').next().unwrap();
            format!("<{holder}><g><filter id='a' href='#b'/></g></{tag}><filter id='b' href='#c'/><filter id='c' href='{c}'/>")
        };
        for holder in ["q:ignored xmlns:q='urn:test'", "foreignObject", "metadata", "style", "text", "use"] {
            let body = held(holder, "#b");
            assert_eq!(opened(&body), svg(&body), "{holder}");
        }
        for holder in ["g", "defs", "a", "symbol", "svg", "tspan"] {
            assert_eq!(opened(&held(holder, "#b")), svg(&held(holder, "")), "{holder}");
        }
    }

    /// usvg takes the first id of an element, so an `xml:id` after an `id` gives it no second link.
    #[test]
    fn an_element_has_one_id() {
        for body in [
            // The same id written twice on an element of a circle nothing links into.
            "<pattern id='b' xml:id='b' href='#c'/><pattern id='c' href='#b'/>",
            // `a` links to an id nothing has.
            "<pattern id='a' href='#x'/><pattern id='b' xml:id='x' href='#c'/><pattern id='c' href='#b'/>",
            "<pattern id='a' href='#x'/><pattern xml:id='b' id='x' href='#c'/><pattern id='c' href='#b'/>",
        ] {
            assert_eq!(opened(body), svg(body));
        }
    }

    #[test]
    fn an_id_given_twice_leaves_no_circle() {
        let body = "<pattern id='a' href='#b'/><pattern id='b' href='#a'/><pattern id='b' href='#c'/><pattern id='c' href='#b'/>";
        let svg = opened(body);
        assert_eq!(svg.matches("href=''").count(), 2, "{svg}");
        assert!(Links::read(&roxmltree::Document::parse(&svg).unwrap()).closing().is_empty(), "{svg}");
    }

    #[test]
    fn many_links_into_one_long_circle_open_it_once() {
        let n = 20_000;
        let circle: String = (0..n).map(|i| format!("<filter id='c{i}' href='#c{}'/>", (i + 1) % n)).collect();
        let into: String = (0..n).map(|i| format!("<filter id='i{i}' href='#c{i}'/>")).collect();
        assert_eq!(opened(&(circle + &into)).matches("href=''").count(), 1);
    }
}
